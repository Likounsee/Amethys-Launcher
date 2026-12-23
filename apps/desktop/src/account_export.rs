//! Safe local persistence for an explicitly requested account-data export.
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

/// Save the server-provided export in Downloads (or the user's home directory).
/// Files are created exclusively and never overwrite an existing export.
pub fn save_export(value: &serde_json::Value) -> Result<PathBuf, String> {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .ok_or_else(|| "Impossible de déterminer le dossier personnel.".to_owned())?;
    let downloads = home.join("Downloads");
    let directory = if downloads.is_dir() { downloads } else { home };
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "L'horloge système est invalide.".to_owned())?
        .as_secs();
    save_export_in(&directory, timestamp, value)
}

fn save_export_in(
    directory: &Path,
    timestamp: u64,
    value: &serde_json::Value,
) -> Result<PathBuf, String> {
    fs::create_dir_all(directory).map_err(|error| error.to_string())?;
    let contents = serde_json::to_vec_pretty(value).map_err(|error| error.to_string())?;
    for suffix in 0..100u32 {
        let name = if suffix == 0 {
            format!("amethys-account-export-{timestamp}.json")
        } else {
            format!("amethys-account-export-{timestamp}-{suffix}.json")
        };
        let path = directory.join(name);
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&path) {
            Ok(mut file) => {
                if let Err(error) = file.write_all(&contents).and_then(|_| file.sync_all()) {
                    let _ = fs::remove_file(&path);
                    return Err(error.to_string());
                }
                return Ok(path);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.to_string()),
        }
    }
    Err("Impossible de créer un nom de fichier unique pour l'export.".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn export_is_written_without_overwriting_existing_files() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let directory = std::env::temp_dir().join(format!("amethys-export-{nonce}"));
        let value = serde_json::json!({"account":{"email":"user@example.test"}});
        let first = save_export_in(&directory, 123, &value).expect("first export");
        let second = save_export_in(&directory, 123, &value).expect("second export");
        assert_ne!(first, second);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(
                &fs::read(&first).expect("read first export")
            )
            .expect("valid JSON"),
            value
        );
        let _ = fs::remove_dir_all(directory);
    }
}
