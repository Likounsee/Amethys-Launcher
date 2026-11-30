//! Native image-file picker used for user-owned game artwork.
use std::path::PathBuf;

/// Opens a native image picker. Cancellation returns Ok(None).
#[cfg(windows)]
pub fn pick_image() -> Result<Option<PathBuf>, String> {
    use std::{ffi::c_void, mem::size_of};
    #[repr(C)]
    struct OpenFileNameW {
        struct_size: u32,
        owner: *mut c_void,
        instance: *mut c_void,
        filter: *const u16,
        custom_filter: *mut u16,
        max_custom_filter: u32,
        filter_index: u32,
        file: *mut u16,
        max_file: u32,
        file_title: *mut u16,
        max_file_title: u32,
        initial_dir: *const u16,
        title: *const u16,
        flags: u32,
        file_offset: u16,
        file_extension: u16,
        default_extension: *const u16,
        custom_data: isize,
        hook: *mut c_void,
        template_name: *const u16,
        reserved: *mut c_void,
        reserved_word: u32,
        flags_ex: u32,
    }
    #[link(name = "comdlg32")]
    #[allow(non_snake_case)]
    extern "system" {
        fn GetOpenFileNameW(file_name: *mut OpenFileNameW) -> i32;
        fn CommDlgExtendedError() -> u32;
    }
    let filter: Vec<u16> = "Images\0*.png;*.jpg;*.jpeg;*.bmp\0Tous les fichiers\0*.*\0\0"
        .encode_utf16()
        .collect();
    let title: Vec<u16> = "Choisir une jaquette pour Amethys\0"
        .encode_utf16()
        .collect();
    let mut file = vec![0u16; 32_768];
    let mut dialog = OpenFileNameW {
        struct_size: size_of::<OpenFileNameW>() as u32,
        owner: std::ptr::null_mut(),
        instance: std::ptr::null_mut(),
        filter: filter.as_ptr(),
        custom_filter: std::ptr::null_mut(),
        max_custom_filter: 0,
        filter_index: 1,
        file: file.as_mut_ptr(),
        max_file: file.len() as u32,
        file_title: std::ptr::null_mut(),
        max_file_title: 0,
        initial_dir: std::ptr::null(),
        title: title.as_ptr(),
        flags: 0x0000_1000 | 0x0000_0800 | 0x0000_0008,
        file_offset: 0,
        file_extension: 0,
        default_extension: std::ptr::null(),
        custom_data: 0,
        hook: std::ptr::null_mut(),
        template_name: std::ptr::null(),
        reserved: std::ptr::null_mut(),
        reserved_word: 0,
        flags_ex: 0,
    };
    let selected = unsafe { GetOpenFileNameW(&mut dialog) };
    if selected == 0 {
        let error = unsafe { CommDlgExtendedError() };
        return if error == 0 {
            Ok(None)
        } else {
            Err(format!("erreur Windows du sélecteur (0x{error:08X})"))
        };
    }
    let length = file
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(file.len());
    Ok(Some(PathBuf::from(
        String::from_utf16(&file[..length]).map_err(|error| error.to_string())?,
    )))
}

#[cfg(target_os = "linux")]
fn parse_picker_output(
    success: bool,
    exit_code: Option<i32>,
    stdout: &[u8],
) -> Result<Option<PathBuf>, String> {
    if success {
        let selected = String::from_utf8_lossy(stdout).trim().to_owned();
        if selected.is_empty() {
            return Err("le sélecteur a renvoyé un chemin vide".to_owned());
        }
        return Ok(Some(PathBuf::from(selected)));
    }
    match exit_code {
        Some(1) => Ok(None), // Zenity and kdialog use 1 for user cancellation.
        Some(code) => Err(format!("le sélecteur a échoué (code {code})")),
        None => Err("le sélecteur s'est terminé sans code de sortie".to_owned()),
    }
}

#[cfg(target_os = "linux")]
pub fn pick_image() -> Result<Option<PathBuf>, String> {
    use std::process::Command;
    let zenity = Command::new("zenity")
        .args([
            "--file-selection",
            "--title=Choisir une jaquette",
            "--file-filter=Images | *.png *.jpg *.jpeg *.bmp",
        ])
        .output();
    match zenity {
        Ok(output) => match parse_picker_output(
            output.status.success(),
            output.status.code(),
            &output.stdout,
        ) {
            Ok(selection) => return Ok(selection),
            Err(_) => {} // A broken/unavailable Zenity must not prevent kdialog fallback.
        },
        Err(_) => {}
    }

    let output = Command::new("kdialog")
        .args(["--getopenfilename", ".", "*.png *.jpg *.jpeg *.bmp|Images"])
        .output()
        .map_err(|error| format!("ni zenity ni kdialog ne sont disponibles : {error}"))?;
    parse_picker_output(output.status.success(), output.status.code(), &output.stdout)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::parse_picker_output;
    use std::path::PathBuf;

    #[test]
    fn picker_output_returns_selected_path() {
        assert_eq!(
            parse_picker_output(true, Some(0), b"/tmp/cover.png\\n").unwrap(),
            Some(PathBuf::from("/tmp/cover.png"))
        );
    }

    #[test]
    fn picker_output_distinguishes_cancellation_from_errors() {
        assert_eq!(parse_picker_output(false, Some(1), b"").unwrap(), None);
        assert!(parse_picker_output(false, Some(2), b"").is_err());
        assert!(parse_picker_output(false, None, b"").is_err());
    }

    #[test]
    fn picker_output_rejects_empty_successful_selection() {
        assert!(parse_picker_output(true, Some(0), b"  \\n").is_err());
    }
}

#[cfg(target_os = "macos")]
pub fn pick_image() -> Result<Option<PathBuf>, String> {
    use std::process::Command;
    let output = Command::new("osascript")
        .args([
            "-e",
            "POSIX path of (choose file with prompt \"Choisir une jaquette\")",
        ])
        .output()
        .map_err(|error| format!("impossible d'ouvrir le sélecteur macOS : {error}"))?;
    if output.status.success() {
        Ok(Some(PathBuf::from(
            String::from_utf8_lossy(&output.stdout).trim(),
        )))
    } else {
        Ok(None)
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub fn pick_image() -> Result<Option<PathBuf>, String> {
    Err("sélecteur de fichiers non pris en charge sur cette plateforme".to_owned())
}
