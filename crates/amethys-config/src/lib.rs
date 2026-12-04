use amethys_errors::{AmethysError, ErrorCode};
use serde::{Deserialize, Serialize};
use std::{
    io,
    path::{Path, PathBuf},
};
use tokio::{
    fs,
    io::{AsyncReadExt, AsyncWriteExt},
};

/// Resolves the shared per-user data directory used by both the agent and CLI.
///
/// AMETHYS_DATA_DIR is an explicit override. Otherwise, the platform's
/// conventional per-user application-data location is used; the current
/// working directory is never used as a fallback.
pub fn data_directory() -> io::Result<PathBuf> {
    resolve_data_directory(
        std::env::var_os("AMETHYS_DATA_DIR"),
        std::env::var_os("APPDATA"),
        std::env::var_os("LOCALAPPDATA"),
        std::env::var_os("HOME"),
        std::env::var_os("XDG_DATA_HOME"),
    )
}

fn resolve_data_directory(
    override_path: Option<std::ffi::OsString>,
    app_data: Option<std::ffi::OsString>,
    local_app_data: Option<std::ffi::OsString>,
    home: Option<std::ffi::OsString>,
    xdg_data_home: Option<std::ffi::OsString>,
) -> io::Result<PathBuf> {
    #[cfg(unix)]
    let _ = (&app_data, &local_app_data);
    #[cfg(target_os = "macos")]
    let _ = &xdg_data_home;
    #[cfg(windows)]
    let _ = (&home, &xdg_data_home);

    if let Some(path) = override_path.filter(|value| !value.is_empty()) {
        let path = PathBuf::from(path);
        if !path.is_absolute() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "AMETHYS_DATA_DIR must be an absolute path",
            ));
        }
        return Ok(path);
    }

    #[cfg(windows)]
    {
        // Environment variables can be present but empty or relative (for
        // example in stripped-down launch environments). Never let either
        // case turn the shared data directory into a path relative to CWD.
        let base = app_data
            .filter(|value| !value.is_empty() && Path::new(value).is_absolute())
            .or_else(|| {
                local_app_data.filter(|value| !value.is_empty() && Path::new(value).is_absolute())
            })
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "APPDATA or LOCALAPPDATA must contain an absolute path to locate Amethys data",
                )
            })?;
        Ok(PathBuf::from(base).join("Amethys"))
    }

    #[cfg(target_os = "macos")]
    {
        let home = home
            .filter(|value| !value.is_empty() && Path::new(value).is_absolute())
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "HOME must contain an absolute path to locate Amethys data",
                )
            })?;
        Ok(PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join("Amethys"))
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(xdg) = xdg_data_home.filter(|value| Path::new(value).is_absolute()) {
            return Ok(PathBuf::from(xdg).join("amethys"));
        }
        let home = home
            .filter(|value| !value.is_empty() && Path::new(value).is_absolute())
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "HOME must contain an absolute path to locate Amethys data",
                )
            })?;
        Ok(PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("amethys"))
    }

    #[cfg(not(any(windows, unix)))]
    {
        let _ = (app_data, local_app_data, home, xdg_data_home);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Amethys data directories are not defined for this operating system",
        ))
    }
}

/// Creates a private application data directory without changing permissions
/// on an existing user-selected directory.
///
/// On Unix, newly-created directories use mode 0700. Existing directories must
/// already be private; Amethys never chmods an arbitrary existing directory.
pub fn prepare_data_directory() -> io::Result<PathBuf> {
    let path = data_directory()?;
    create_private_data_directory(&path)?;
    Ok(path)
}

fn is_link_or_reparse_point(metadata: &std::fs::Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn reject_linked_ancestors(path: &Path) -> io::Result<()> {
    for ancestor in path
        .ancestors()
        .filter(|ancestor| !ancestor.as_os_str().is_empty())
    {
        match std::fs::symlink_metadata(ancestor) {
            Ok(metadata) if is_link_or_reparse_point(&metadata) || !metadata.is_dir() => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Amethys data directory ancestry must contain only real directories",
                ));
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn create_private_data_directory(path: &Path) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        reject_linked_ancestors(parent)?;
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt};

        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true).mode(0o700);
        match builder.create(path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }

        let metadata = std::fs::symlink_metadata(path)?;
        if is_link_or_reparse_point(&metadata) || !metadata.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Amethys data directory must be a real directory, not a symlink or file",
            ));
        }
        if metadata.mode() & 0o077 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Amethys data directory is accessible by other users; set its permissions to 0700",
            ));
        }
    }

    #[cfg(not(unix))]
    {
        match std::fs::create_dir_all(path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        let metadata = std::fs::symlink_metadata(path)?;
        if is_link_or_reparse_point(&metadata) || !metadata.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Amethys data directory must be a real directory, not a symlink or file",
            ));
        }
    }

    if let Some(parent) = path.parent() {
        reject_linked_ancestors(parent)?;
    }
    Ok(())
}

/// Maximum accepted size for the user-controlled configuration file.
const MAX_CONFIG_FILE_SIZE: u64 = 1024 * 1024;

/// User-level application settings.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct AppConfig {
    pub schema_version: u32,
    pub start_agent_with_session: bool,
    pub offline_reminder_days: u32,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            schema_version: 1,
            start_agent_with_session: true,
            offline_reminder_days: 7,
        }
    }
}

/// Replaces a configuration file without relying on Windows rename-overwrite semantics.
async fn replace_config_file(temporary: &Path, path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        if fs::try_exists(path).await? {
            let backup = path.with_extension(format!("{}.bak", uuid::Uuid::new_v4()));
            fs::rename(path, &backup).await?;
            if let Err(replace_error) = fs::rename(temporary, path).await {
                let restore_result = fs::rename(&backup, path).await;
                let _cleanup_result = fs::remove_file(temporary).await;
                return match restore_result {
                    Ok(()) => Err(replace_error),
                    Err(restore_error) => Err(io::Error::new(
                        restore_error.kind(),
                        format!(
                            "Replacement failed ({replace_error}); previous configuration remains recoverable at {} ({restore_error}).",
                            backup.display()
                        ),
                    )),
                };
            }
            // The new file is already installed. A stale backup is harmless,
            // so cleanup failure must not report the successful save as failed.
            let _cleanup_result = fs::remove_file(backup).await;
            return Ok(());
        }
    }

    fs::rename(temporary, path).await
}

impl AppConfig {
    /// Loads configuration; defaults are used only when the file is absent.
    pub async fn load(path: impl AsRef<Path>) -> Result<Self, AmethysError> {
        let path = path.as_ref();
        let file = match fs::File::open(path).await {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(error) => {
                return Err(AmethysError::new(
                    ErrorCode::ConfigurationRead,
                    format!("Could not read {}: {error}", path.display()),
                ));
            }
        };
        let mut bytes = Vec::new();
        file.take(MAX_CONFIG_FILE_SIZE + 1)
            .read_to_end(&mut bytes)
            .await
            .map_err(|error| {
                AmethysError::new(
                    ErrorCode::ConfigurationRead,
                    format!("Could not read {}: {error}", path.display()),
                )
            })?;
        if bytes.len() as u64 > MAX_CONFIG_FILE_SIZE {
            return Err(AmethysError::new(
                ErrorCode::ConfigurationRead,
                format!(
                    "Configuration file exceeds the maximum size of {MAX_CONFIG_FILE_SIZE} bytes."
                ),
            ));
        }
        let config: Self = serde_json::from_slice(&bytes).map_err(|error| {
            AmethysError::new(
                ErrorCode::ConfigurationRead,
                format!("Configuration file is invalid: {error}"),
            )
        })?;
        if config.schema_version != 1 {
            return Err(AmethysError::new(
                ErrorCode::ConfigurationRead,
                format!(
                    "Unsupported configuration schema version {} (supported: 1).",
                    config.schema_version
                ),
            ));
        }
        Ok(config)
    }

    /// Saves through a temporary file so an interrupted write cannot truncate the previous file.
    pub async fn save(&self, path: impl AsRef<Path>) -> Result<(), AmethysError> {
        if self.schema_version != 1 {
            return Err(AmethysError::new(
                ErrorCode::ConfigurationWrite,
                format!(
                    "Unsupported configuration schema version {} (supported: 1).",
                    self.schema_version
                ),
            ));
        }

        let path = path.as_ref();
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            fs::create_dir_all(parent).await.map_err(|error| {
                AmethysError::new(
                    ErrorCode::ConfigurationWrite,
                    format!("Could not create {}: {error}", parent.display()),
                )
            })?;
        }
        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|error| AmethysError::new(ErrorCode::ConfigurationWrite, error.to_string()))?;
        // A unique sibling avoids collisions between concurrent saves and keeps the
        // final rename on the same filesystem.
        let temporary = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
        let mut file = match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .await
        {
            Ok(file) => file,
            Err(error) => {
                return Err(AmethysError::new(
                    ErrorCode::ConfigurationWrite,
                    format!("Could not create {}: {error}", temporary.display()),
                ));
            }
        };
        if let Err(error) = file.write_all(&bytes).await {
            drop(file);
            let _cleanup_result = fs::remove_file(&temporary).await;
            return Err(AmethysError::new(
                ErrorCode::ConfigurationWrite,
                format!("Could not write {}: {error}", temporary.display()),
            ));
        }
        if let Err(error) = file.sync_all().await {
            drop(file);
            let _cleanup_result = fs::remove_file(&temporary).await;
            return Err(AmethysError::new(
                ErrorCode::ConfigurationWrite,
                format!("Could not sync {}: {error}", temporary.display()),
            ));
        }
        drop(file);

        if let Err(error) = replace_config_file(&temporary, path).await {
            let _cleanup_result = fs::remove_file(&temporary).await;
            return Err(AmethysError::new(
                ErrorCode::ConfigurationWrite,
                format!("Could not replace {}: {error}", path.display()),
            ));
        }

        // Persist the directory entry update on Unix as well as the file
        // contents. Without this, a power loss can lose the rename itself.
        #[cfg(unix)]
        {
            let parent = path
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."));
            std::fs::File::open(parent)
                .and_then(|directory| directory.sync_all())
                .map_err(|error| {
                    AmethysError::new(
                        ErrorCode::ConfigurationWrite,
                        format!(
                            "Could not sync configuration directory {}: {error}",
                            parent.display()
                        ),
                    )
                })?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{AppConfig, resolve_data_directory};
    use std::{ffi::OsString, io, path::Path};

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn data_directory_prefers_absolute_xdg_location() {
        let path = resolve_data_directory(
            None,
            None,
            None,
            Some(OsString::from("/home/tester")),
            Some(OsString::from("/mnt/data")),
        )
        .expect("XDG data directory resolves");
        assert_eq!(path, Path::new("/mnt/data/amethys"));
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn data_directory_ignores_relative_xdg_location() {
        let path = resolve_data_directory(
            None,
            None,
            None,
            Some(OsString::from("/home/tester")),
            Some(OsString::from("relative/data")),
        )
        .expect("home data directory resolves");
        assert_eq!(path, Path::new("/home/tester/.local/share/amethys"));
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn data_directory_rejects_relative_home_when_xdg_is_unusable() {
        let error = resolve_data_directory(
            None,
            None,
            None,
            Some(OsString::from("relative/home")),
            Some(OsString::from("relative/data")),
        )
        .expect_err("relative HOME must not create a CWD-relative data directory");
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }

    #[cfg(unix)]
    #[test]
    fn newly_created_data_directory_is_private_to_its_owner() {
        use std::os::unix::fs::PermissionsExt;

        let path = std::env::temp_dir().join(format!("amethys-private-{}", uuid::Uuid::new_v4()));
        super::create_private_data_directory(&path).expect("private directory is created");
        let mode = std::fs::metadata(&path)
            .expect("directory metadata is available")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o700);
        std::fs::remove_dir(path).expect("temporary directory is removed");
    }

    #[cfg(unix)]
    #[test]
    fn existing_public_data_directory_is_rejected_without_changing_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let path = std::env::temp_dir().join(format!("amethys-public-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&path).expect("temporary directory is created");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
            .expect("initial permissions are set");

        let error = super::create_private_data_directory(&path)
            .expect_err("public directory must be rejected");
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        let mode = std::fs::metadata(&path)
            .expect("directory metadata is available")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o755, "Amethys must not alter existing permissions");
        std::fs::remove_dir(path).expect("temporary directory is removed");
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_data_directory_ancestor_is_rejected_before_creation() {
        let root = std::env::temp_dir().join(format!(
            "amethys-parent-symlink-{}",
            uuid::Uuid::new_v4()
        ));
        let outside = root.join("outside");
        let linked_parent = root.join("linked-parent");
        std::fs::create_dir_all(&outside).expect("outside directory is created");
        std::os::unix::fs::symlink(&outside, &linked_parent)
            .expect("parent symlink is created");

        let redirected = linked_parent.join("new-data");
        let error = super::create_private_data_directory(&redirected)
            .expect_err("symlinked parent must be rejected");
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert!(
            !outside.join("new-data").exists(),
            "creation must not follow a symlinked ancestor"
        );

        std::fs::remove_file(linked_parent).expect("parent symlink is removed");
        std::fs::remove_dir(outside).expect("outside directory is removed");
        std::fs::remove_dir(root).expect("fixture root is removed");
    }

    #[cfg(unix)]
    #[test]
    fn symlink_data_directory_is_rejected() {
        let root = std::env::temp_dir().join(format!("amethys-symlink-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).expect("fixture root is created");
        let target = root.join("target");
        std::fs::create_dir(&target).expect("target directory is created");
        let link = root.join("link");
        std::os::unix::fs::symlink(&target, &link).expect("directory symlink is created");

        let error = super::create_private_data_directory(&link)
            .expect_err("symlink data directory must be rejected");
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        std::fs::remove_file(link).expect("symlink is removed");
        std::fs::remove_dir(target).expect("target is removed");
        std::fs::remove_dir(root).expect("fixture root is removed");
    }

    #[test]
    fn data_directory_rejects_a_relative_override() {
        let error = resolve_data_directory(
            Some(OsString::from("relative/amethys")),
            Some(OsString::from("/unused/appdata")),
            Some(OsString::from("/unused/local")),
            Some(OsString::from("/unused/home")),
            Some(OsString::from("/unused/xdg")),
        )
        .expect_err("relative data directory overrides must be rejected");
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert!(error.to_string().contains("AMETHYS_DATA_DIR"));
    }

    #[test]
    fn data_directory_override_has_priority() {
        let override_path = if cfg!(windows) {
            r"C:\custom\amethys"
        } else {
            "/custom/amethys"
        };
        let path = resolve_data_directory(
            Some(OsString::from(override_path)),
            Some(OsString::from("/unused/appdata")),
            Some(OsString::from("/unused/local")),
            Some(OsString::from("/unused/home")),
            Some(OsString::from("/unused/xdg")),
        )
        .expect("explicit override resolves");
        assert_eq!(path, Path::new(override_path));
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn data_directory_requires_home_when_xdg_is_unusable() {
        let error = resolve_data_directory(None, None, None, None, None)
            .expect_err("missing HOME must not fall back to current directory");
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }

    #[cfg(windows)]
    #[test]
    fn data_directory_prefers_roaming_app_data() {
        let path = resolve_data_directory(
            None,
            Some(OsString::from(r"C:\Users\tester\AppData\Roaming")),
            Some(OsString::from(r"C:\Users\tester\AppData\Local")),
            None,
            None,
        )
        .expect("APPDATA resolves");
        assert_eq!(path, Path::new(r"C:\Users\tester\AppData\Roaming\Amethys"));
    }

    #[cfg(windows)]
    #[test]
    fn data_directory_falls_back_to_local_app_data() {
        let path = resolve_data_directory(
            None,
            None,
            Some(OsString::from(r"C:\Users\tester\AppData\Local")),
            None,
            None,
        )
        .expect("LOCALAPPDATA fallback resolves");
        assert_eq!(path, Path::new(r"C:\Users\tester\AppData\Local\Amethys"));
    }

    #[cfg(windows)]
    #[test]
    fn data_directory_ignores_empty_or_relative_roaming_app_data() {
        for invalid_app_data in ["", "relative/appdata"] {
            let path = resolve_data_directory(
                None,
                Some(OsString::from(invalid_app_data)),
                Some(OsString::from(r"C:\Users\tester\AppData\Local")),
                None,
                None,
            )
            .expect("valid LOCALAPPDATA must be used as fallback");
            assert_eq!(path, Path::new(r"C:\Users\tester\AppData\Local\Amethys"));
        }
    }

    #[cfg(windows)]
    #[test]
    fn data_directory_requires_an_app_data_root() {
        let error = resolve_data_directory(None, None, None, None, None)
            .expect_err("missing app data variables must fail");
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn data_directory_uses_application_support() {
        let path = resolve_data_directory(
            None,
            None,
            None,
            Some(OsString::from("/Users/tester")),
            None,
        )
        .expect("macOS data directory resolves");
        assert_eq!(
            path,
            Path::new("/Users/tester/Library/Application Support/Amethys")
        );
    }

    #[tokio::test]
    async fn missing_file_returns_defaults() {
        let path = std::env::temp_dir().join(format!("amethys-{}.json", uuid::Uuid::new_v4()));
        assert_eq!(
            AppConfig::load(path).await.expect("default config"),
            AppConfig::default()
        );
    }

    #[tokio::test]
    async fn load_rejects_unsupported_schema_versions() {
        let path = std::env::temp_dir().join(format!("amethys-{}.json", uuid::Uuid::new_v4()));
        tokio::fs::write(&path, r#"{"schema_version":2}"#)
            .await
            .expect("future-version fixture is written");

        let error = AppConfig::load(&path)
            .await
            .expect_err("unsupported schema must fail");
        assert_eq!(error.code(), amethys_errors::ErrorCode::ConfigurationRead);
        assert!(
            error
                .message()
                .contains("Unsupported configuration schema version 2")
        );
        tokio::fs::remove_file(path)
            .await
            .expect("fixture is removed");
    }

    #[tokio::test]
    async fn load_rejects_oversized_configuration_without_reading_it_all() {
        let path = std::env::temp_dir().join(format!("amethys-{}.json", uuid::Uuid::new_v4()));
        let oversized = vec![b' '; (super::MAX_CONFIG_FILE_SIZE + 1) as usize];
        tokio::fs::write(&path, oversized)
            .await
            .expect("oversized config fixture is written");

        let error = AppConfig::load(&path)
            .await
            .expect_err("oversized configuration must be rejected");
        assert_eq!(error.code(), amethys_errors::ErrorCode::ConfigurationRead);
        assert!(error.message().contains("maximum size"));

        tokio::fs::remove_file(path)
            .await
            .expect("temporary config is removed");
    }

    #[tokio::test]
    async fn save_rejects_unsupported_schema_versions_without_touching_file() {
        let path = std::env::temp_dir().join(format!("amethys-{}.json", uuid::Uuid::new_v4()));
        let original =
            r#"{"schema_version":1,"start_agent_with_session":false,"offline_reminder_days":21}"#;
        tokio::fs::write(&path, original)
            .await
            .expect("original config is written");

        let unsupported = AppConfig {
            schema_version: 2,
            start_agent_with_session: true,
            offline_reminder_days: 30,
        };
        let error = unsupported
            .save(&path)
            .await
            .expect_err("unsupported schema must fail");
        assert_eq!(error.code(), amethys_errors::ErrorCode::ConfigurationWrite);
        assert!(
            error
                .message()
                .contains("Unsupported configuration schema version 2")
        );
        assert_eq!(
            tokio::fs::read_to_string(&path)
                .await
                .expect("original remains"),
            original
        );

        tokio::fs::remove_file(path)
            .await
            .expect("fixture is removed");
    }

    #[tokio::test]
    async fn save_supports_a_relative_filename_in_the_current_directory() {
        let filename = format!("amethys-{}.json", uuid::Uuid::new_v4());
        let path = std::path::Path::new(&filename);
        let config = AppConfig {
            schema_version: 1,
            start_agent_with_session: false,
            offline_reminder_days: 14,
        };

        config
            .save(path)
            .await
            .expect("relative config save succeeds");
        assert_eq!(
            AppConfig::load(path).await.expect("saved config loads"),
            config
        );
        tokio::fs::remove_file(path)
            .await
            .expect("temporary test config is removed");
    }

    #[tokio::test]
    async fn saving_replaces_an_existing_configuration() {
        let path = std::env::temp_dir().join(format!("amethys-{}.json", uuid::Uuid::new_v4()));
        let first = AppConfig::default();
        first.save(&path).await.expect("initial save succeeds");

        let second = AppConfig {
            schema_version: 1,
            start_agent_with_session: false,
            offline_reminder_days: 30,
        };
        second.save(&path).await.expect("replacement save succeeds");
        assert_eq!(
            AppConfig::load(&path).await.expect("replacement loads"),
            second
        );

        let third = AppConfig {
            schema_version: 1,
            start_agent_with_session: true,
            offline_reminder_days: 3,
        };
        third
            .save(&path)
            .await
            .expect("second replacement succeeds");
        assert_eq!(
            AppConfig::load(&path)
                .await
                .expect("second replacement loads"),
            third
        );
        tokio::fs::remove_file(path)
            .await
            .expect("test config is removed");
    }
}
