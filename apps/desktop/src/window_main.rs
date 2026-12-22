#![cfg_attr(windows, windows_subsystem = "windows")]

//! Amethys Launcher desktop application rendered by GhostEngine 2D V1 and hosted through its public DesktopHost API.
//!
//! Run with: cargo run --release --manifest-path apps/desktop/Cargo.toml --bin amethys-launcher
//! Wheel = scroll; the sidebar switches pages. The Library page loads real Core entries,
//! refreshes the library, safely launches configured executables and removes local entries.
//! Tab / Shift+Tab / Enter navigate with the keyboard; Esc cancels, goes back, then quits.
//!
//! `--snapshot DIR` replays a scripted session and writes PNG captures without opening a
//! window. `--size WxH` sets the capture size (default 1440x900).

use amethys_desktop::app::{App, MIN_H, MIN_W, WIN_H, WIN_W};
use amethys_desktop::core_client;
use amethys_desktop::covers::CoverStore;
use amethys_desktop::gfx::{save_png, Action, Fonts, Page, BG};
use ghostengine::prelude::{
    ClipboardAction, DesktopHost, Framebuffer, HostEvent, HostRunControl, HostWindowConfig,
    InputState, Point,
};
use std::{path::PathBuf, time::Instant};

const ASSETS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/assets");

type SnapshotResult = Result<(), Box<dyn std::error::Error>>;
type SnapshotShot<'a> = dyn FnMut(&mut App, &str, InputState) -> SnapshotResult + 'a;

fn resolve_snapshot_dir(args: &[String]) -> Result<Option<PathBuf>, String> {
    let mut snapshot_flags = args
        .iter()
        .enumerate()
        .filter(|(_, argument)| argument.as_str() == "--snapshot");
    let Some((index, _)) = snapshot_flags.next() else {
        return Ok(None);
    };
    if snapshot_flags.next().is_some() {
        return Err(amethys_desktop::locale::t(
            "launcher.snapshot_option_repeated",
        ));
    }
    let Some(value) = args.get(index + 1) else {
        return Err(amethys_desktop::locale::t(
            "launcher.valeur_manquante_apres_snapshot_indiquez_le",
        ));
    };
    if value.is_empty() || value.starts_with("--") {
        return Err(amethys_desktop::locale::t(
            "launcher.valeur_invalide_apres_snapshot_indiquez_un",
        ));
    }
    Ok(Some(PathBuf::from(value)))
}

fn resolve_font_dir(args: &[String]) -> Result<Option<PathBuf>, String> {
    let mut font_dir = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--snapshot" | "--size" => {
                index += 2;
            }
            argument if argument.starts_with("--") => {
                return Err(amethys_desktop::locale::tf(
                    "launcher.option_inconnue",
                    &[("argument", argument)],
                ));
            }
            value => {
                if value.is_empty() {
                    return Err(amethys_desktop::locale::t(
                        "launcher.le_chemin_des_polices_ne_peut",
                    ));
                }
                if font_dir.replace(PathBuf::from(value)).is_some() {
                    return Err(amethys_desktop::locale::t(
                        "launcher.un_seul_chemin_de_polices_peut",
                    ));
                }
                index += 1;
            }
        }
    }
    Ok(font_dir)
}

/// Headless captures are bounded to 8K UHD to avoid accidental huge framebuffer allocations.
const MAX_SNAPSHOT_PIXELS: u64 = 7_680 * 4_320;

fn parse_size(text: &str) -> Option<(u32, u32)> {
    let (w, h) = text.split_once(['x', 'X'])?;
    let size = (w.trim().parse().ok()?, h.trim().parse().ok()?);
    let pixel_count = u64::from(size.0) * u64::from(size.1);
    (size.0 > 0 && size.1 > 0 && pixel_count <= MAX_SNAPSHOT_PIXELS).then_some(size)
}

fn resolve_size(args: &[String]) -> Result<(u32, u32), String> {
    let mut size_flags = args
        .iter()
        .enumerate()
        .filter(|(_, argument)| argument.as_str() == "--size");
    let Some((index, _)) = size_flags.next() else {
        return Ok((WIN_W, WIN_H));
    };
    if size_flags.next().is_some() {
        return Err("launcher.option_size_fournie_plusieurs_fois".to_owned());
    }
    let Some(value) = args.get(index + 1) else {
        return Err(amethys_desktop::locale::t(
            "launcher.valeur_manquante_apres_size_format_attendu",
        ));
    };
    parse_size(value).ok_or_else(|| {
        amethys_desktop::locale::tf(
            "launcher.dimension_invalide_pour_size_format_attendu",
            &[("value", &(format!("{:?}", value)).to_string())],
        )
    })
}

fn write_snapshot_error(args: &[String], message: &str) {
    if let Ok(Some(directory)) = resolve_snapshot_dir(args) {
        if std::fs::create_dir_all(&directory).is_ok() {
            let _ = std::fs::write(directory.join("snapshot-error.txt"), message);
        }
    }
}

fn main() {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let snapshot_directory = resolve_snapshot_dir(&args).ok().flatten();
    let previous_panic_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic_info| {
        if let Some(directory) = snapshot_directory.as_ref() {
            if std::fs::create_dir_all(directory).is_ok() {
                let location = panic_info
                    .location()
                    .map(|location| {
                        format!(
                            " at {}:{}:{}",
                            location.file(),
                            location.line(),
                            location.column()
                        )
                    })
                    .unwrap_or_default();
                let payload = panic_info
                    .payload()
                    .downcast_ref::<&str>()
                    .copied()
                    .or_else(|| {
                        panic_info
                            .payload()
                            .downcast_ref::<String>()
                            .map(String::as_str)
                    })
                    .unwrap_or("non-string panic payload");
                let _ = std::fs::write(
                    directory.join("snapshot-error.txt"),
                    format!("panic{location}: {payload}"),
                );
            }
        }
        previous_panic_hook(panic_info);
    }));

    if let Err(error) = run() {
        write_snapshot_error(&args, &format!("{error:#}"));
        eprintln!(
            "{}",
            amethys_desktop::locale::tf(
                "launcher.failed_to_start",
                &[("error", &format!("{error:#}"))]
            )
        );
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let snapshot = resolve_snapshot_dir(&args)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidInput, error))?;
    let (width, height) = resolve_size(&args)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidInput, error))?;
    let font_dir = resolve_font_dir(&args)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidInput, error))?;
    // The window closure must be 'static: leak the fonts for the process lifetime.
    let assets_dir = std::env::current_exe()
        .ok()
        .and_then(|path| path.canonicalize().ok())
        .and_then(|path| {
            let parent = path.parent()?;
            let assets = parent.join("assets").canonicalize().ok()?;
            (assets.is_dir() && assets.starts_with(parent)).then_some(assets)
        })
        .unwrap_or_else(|| PathBuf::from(ASSETS));
    let fonts_dir = font_dir.unwrap_or_else(|| assets_dir.join("fonts"));
    let fonts: &'static Fonts = Box::leak(Box::new(Fonts::load(&fonts_dir)?));
    let media_store: Option<&'static amethys_media::MediaStore> =
        amethys_config::data_directory().ok().map(|root| {
            Box::leak(Box::new(amethys_media::MediaStore::new(root)))
                as &'static amethys_media::MediaStore
        });
    if let Some(store) = media_store {
        if let Err(error) = store.prepare() {
            eprintln!(
                "{}",
                amethys_desktop::locale::tf(
                    "launcher.media_dirs_failed",
                    &[("error", &error.to_string())]
                )
            );
        }
    }
    let media_library_dir = media_store.map(|store| store.library_root());
    let covers: &'static mut CoverStore = Box::leak(Box::new(CoverStore::load_with_library(
        &assets_dir.join("covers-disabled"), // pas de PNG fournis : jaquettes dessinées par le moteur
        media_library_dir.as_deref(),
    )));
    core_client::begin_desktop_session();

    // Headless snapshots need a deterministic, fully loaded library before replay.
    // The interactive desktop starts immediately and retrieves Core data in the background.
    let mut app = if snapshot.is_some() {
        let library = core_client::list_games_or_start_agent();
        App::with_size(fonts, covers, media_store, library, width, height)
    } else {
        let mut app = App::with_size(fonts, covers, media_store, Ok(Vec::new()), width, height);
        app.start_library_load();
        app.start_update_check();
        app
    };

    if let Some(dir) = snapshot {
        let result = match replay(&mut app, dir.clone(), width, height) {
            Ok(()) => Ok(()),
            Err(error) => {
                let _ = std::fs::create_dir_all(&dir);
                let _ = std::fs::write(dir.join("snapshot-error.txt"), error.to_string());
                Err(error)
            }
        };
        drop(app);
        return result;
    }

    let window_config =
        HostWindowConfig::new("Amethys Launcher", width, height).with_min_inner_size(MIN_W, MIN_H);
    let host_result =
        DesktopHost::run_with_config_control(window_config, move |fb, events, clipboard| {
            if events
                .iter()
                .any(|event| matches!(event, HostEvent::CloseRequested))
            {
                return HostRunControl::Exit;
            }
            let input = events
                .into_iter()
                .find_map(|event| match event {
                    HostEvent::Input(input) => Some(input),
                    _ => None,
                })
                .unwrap_or_default();
            let frame_started = Instant::now();
            let mut outcome = app.frame(fb, &input);
            if let Some(text) = app.take_account_clipboard_request() {
                // The Zeroizing request buffer is cleared after this block. GhostEngine's
                // clipboard action currently requires an owned String, and the OS clipboard
                // is outside this process-memory zeroization boundary.
                let result = clipboard
                    .resolve(&ClipboardAction::Copy(text.to_string()))
                    .map(|_| ())
                    .map_err(|error| error.to_string());
                app.report_account_clipboard_result(result);
                let follow_up = app.frame(fb, &InputState::default());
                outcome.redraw_soon |= follow_up.redraw_soon;
                outcome.should_quit |= follow_up.should_quit;
            }
            if outcome.should_quit {
                HostRunControl::Exit
            } else if outcome.redraw_soon {
                HostRunControl::RedrawAfter(
                    amethys_desktop::app::FRAME_INTERVAL.saturating_sub(frame_started.elapsed()),
                )
            } else {
                HostRunControl::Wait
            }
        });
    host_result?;
    Ok(())
}

fn at(p: Point) -> InputState {
    InputState {
        mouse_position: Some(p),
        ..Default::default()
    }
}

fn press(p: Point) -> InputState {
    InputState {
        left_mouse_down: true,
        left_mouse_pressed: true,
        ..at(p)
    }
}

fn release(p: Point) -> InputState {
    InputState {
        left_mouse_released: true,
        ..at(p)
    }
}

/// Scripted session using the same `App::frame` the window calls.
fn replay(
    app: &mut App,
    dir: PathBuf,
    width: u32,
    height: u32,
) -> Result<(), Box<dyn std::error::Error>> {
    std::fs::create_dir_all(&dir)?;
    let mut fb = Framebuffer::new(width, height, BG)?;
    // One frame with the real input, then idle frames at the same pointer position until
    // every animation (hover fade, page fade, toast slide) has settled.
    let mut shot = |app: &mut App, name: &str, input: InputState| -> SnapshotResult {
        let pointer = input.mouse_position;
        app.frame(&mut fb, &input);
        let rest = InputState {
            mouse_position: pointer,
            ..Default::default()
        };
        for _ in 0..40 {
            if !app.frame(&mut fb, &rest).redraw_soon {
                break;
            }
            // Headless captures have no native event loop to pace animation frames.
            std::thread::sleep(amethys_desktop::app::FRAME_INTERVAL);
        }
        save_png(&fb, height, &dir.join(format!("{name}.png")))?;
        Ok(())
    };
    let click = |app: &mut App,
                 shot: &mut SnapshotShot<'_>,
                 name: &str,
                 target: Option<Point>|
     -> Result<bool, Box<dyn std::error::Error>> {
        let Some(point) = target else {
            return Ok(false);
        };
        shot(app, &format!("{name}-press"), press(point))?;
        shot(app, name, release(point))?;
        Ok(true)
    };

    shot(app, "01-bibliotheque", at(Point::new(width as i32 / 2, 40)))?;
    let card = app.find_hit(|a| matches!(a, Action::SelectGame(_)));
    if let Some(p) = card {
        shot(app, "02-survol-carte", at(p))?;
    }
    shot(
        app,
        "03-defilement",
        InputState {
            scroll_delta_y: 600,
            ..at(Point::new(width as i32 / 2, height as i32 / 2))
        },
    )?;
    shot(
        app,
        "04-defilement-conserve",
        at(Point::new(width as i32 / 2, height as i32 / 2)),
    )?;
    shot(
        app,
        "05-haut",
        InputState {
            scroll_delta_y: -4000,
            ..at(Point::new(width as i32 / 2, height as i32 / 2))
        },
    )?;

    let filter = app.find_hit(|a| matches!(a, Action::LibFilter(1)));
    click(app, &mut shot, "06-filtre-plateforme", filter)?;
    let sort = app.find_hit(|a| matches!(a, Action::SetLibrarySort(2)));
    click(app, &mut shot, "07-tri-etat", sort)?;
    let all = app.find_hit(|a| matches!(a, Action::LibFilter(0)));
    click(app, &mut shot, "08-filtre-tous", all)?;

    let search = app.find_hit(|a| matches!(a, Action::FocusLibrarySearch));
    if click(app, &mut shot, "09-recherche-focus", search)? {
        let typed = InputState {
            pressed_characters: "zzzz".chars().collect(),
            ..Default::default()
        };
        shot(app, "10-recherche-sans-resultat", typed)?;
        let clear = app.find_hit(|a| matches!(a, Action::ClearSearch));
        click(app, &mut shot, "11-recherche-effacee", clear)?;
    }

    let card = app.find_hit(|a| matches!(a, Action::SelectGame(_)));
    if card.is_none() {
        // On narrow layouts the stat tiles and filters can push the first
        // game card below the initial viewport. Scroll to it so every capture
        // size exercises the actual local game-detail page.
        shot(
            app,
            "12-bibliotheque-jeux",
            InputState {
                scroll_delta_y: 8_000,
                ..at(Point::new(width as i32 / 2, height as i32 / 2))
            },
        )?;
    }
    let card = app.find_hit(|a| matches!(a, Action::SelectGame(_)));
    click(app, &mut shot, "12-fiche", card)?;
    let edit = app.find_hit(|a| matches!(a, Action::EditExecutable));
    click(app, &mut shot, "13-fiche-edition", edit)?;
    let cancel = app.find_hit(|a| matches!(a, Action::CancelExecutableEdit));
    click(app, &mut shot, "14-fiche-annuler", cancel)?;
    let remove = app.find_hit(|a| matches!(a, Action::RemoveGame(_)));
    click(app, &mut shot, "15-dialogue-retrait", remove)?;
    let keep = app.find_hit(|a| matches!(a, Action::CancelRemoveGame));
    click(app, &mut shot, "16-dialogue-annule", keep)?;
    let back = app.find_hit(|a| matches!(a, Action::Go(Page::Library)));
    click(app, &mut shot, "17-retour-bibliotheque", back)?;

    // Settings is anchored to the bottom of the full sidebar. Keep the
    // headless replay deterministic if hit discovery misses this final item.
    let settings = app
        .find_hit(|a| matches!(a, Action::Go(Page::Settings)))
        .or_else(|| Some(Point::new(40, height as i32 - 50)));
    click(app, &mut shot, "18-parametres", settings)?;
    // Navigation entries are fixed in the sidebar. Use their actual hit-box
    // centers as a fallback when a preceding animated transition leaves the
    // scripted hit map temporarily empty.
    let store = app
        .find_hit(|a| matches!(a, Action::Go(Page::Store)))
        .or_else(|| Some(Point::new(40, 178)));
    click(app, &mut shot, "19-boutique", store)?;
    let library = app
        .find_hit(|a| matches!(a, Action::Go(Page::Library)))
        .or_else(|| Some(Point::new(40, 128)));
    click(app, &mut shot, "20-bibliotheque-retour", library)?;

    // Keyboard navigation: two Tab presses, then Enter on the focused element.
    shot(
        app,
        "21-clavier-tab",
        InputState {
            tab_pressed: true,
            ..Default::default()
        },
    )?;
    shot(
        app,
        "22-clavier-tab-2",
        InputState {
            tab_pressed: true,
            ..Default::default()
        },
    )?;

    // Stats overlay (the interactive benchmark is not run during captures).
    let chip = Point::new(width as i32 - 12 - 125, height as i32 - 12 - 17);
    click(app, &mut shot, "23-stats", Some(chip))?;

    // Reuse the same App while changing only the physical framebuffer size.
    // This exercises the resize path itself (not just fresh startup at each
    // resolution), matching a user dragging a window through different ratios.
    for (resize_width, resize_height) in [
        (800, 600),   // 4:3 baseline
        (1280, 720),  // standard 16:9
        (1024, 600),  // compact window
        (3440, 1440), // ultrawide
        (3840, 2160), // 4K
    ] {
        let mut resized = Framebuffer::new(resize_width, resize_height, BG)?;
        for _ in 0..3 {
            app.frame(&mut resized, &InputState::default());
        }
        save_png(
            &resized,
            resize_height,
            &dir.join(format!("24-resize-{resize_width}x{resize_height}.png")),
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{parse_size, resolve_font_dir, resolve_size, resolve_snapshot_dir, WIN_H, WIN_W};
    use std::path::PathBuf;

    #[test]
    fn resolves_optional_font_directory_alongside_capture_options() {
        let args = [
            "--snapshot".to_owned(),
            "captures".to_owned(),
            "--size".to_owned(),
            "1280x720".to_owned(),
            "custom-fonts".to_owned(),
        ];
        assert_eq!(
            resolve_font_dir(&args).unwrap(),
            Some(PathBuf::from("custom-fonts")),
        );
        assert_eq!(resolve_font_dir(&[]).unwrap(), None);
    }

    #[test]
    fn rejects_unknown_options_and_multiple_font_directories() {
        assert!(resolve_font_dir(&["--unknown".to_owned()]).is_err());
        assert!(resolve_font_dir(&["fonts-a".to_owned(), "fonts-b".to_owned()]).is_err());
    }

    #[test]
    fn parses_snapshot_dimensions_with_both_separator_cases() {
        assert_eq!(parse_size("1280x720"), Some((1280, 720)));
        assert_eq!(parse_size("2560X1440"), Some((2560, 1440)));
        assert_eq!(parse_size(" 3840 x 2160 "), Some((3840, 2160)));
    }

    #[test]
    fn resolves_snapshot_output_directory_only_when_flag_is_present() {
        assert_eq!(resolve_snapshot_dir(&[]).unwrap(), None);
        assert_eq!(
            resolve_snapshot_dir(&["--snapshot".to_owned(), "captures".to_owned()]).unwrap(),
            Some(PathBuf::from("captures")),
        );
    }

    #[test]
    fn rejects_missing_or_option_like_snapshot_directory() {
        assert!(resolve_snapshot_dir(&["--snapshot".to_owned()]).is_err());
        assert!(resolve_snapshot_dir(&["--snapshot".to_owned(), "--size".to_owned()]).is_err());
        assert!(resolve_snapshot_dir(&["--snapshot".to_owned(), String::new()]).is_err());
    }

    #[test]
    fn rejects_duplicate_snapshot_directory_options() {
        let args = [
            "--snapshot".to_owned(),
            "first".to_owned(),
            "--snapshot".to_owned(),
            "second".to_owned(),
        ];
        assert!(resolve_snapshot_dir(&args)
            .unwrap_err()
            .contains("plusieurs fois"));
    }

    #[test]
    fn rejects_duplicate_snapshot_size_options() {
        let args = [
            "--size".to_owned(),
            "1280x720".to_owned(),
            "--size".to_owned(),
            "1920x1080".to_owned(),
        ];
        assert_eq!(
            resolve_size(&args).unwrap_err(),
            amethys_desktop::locale::t("launcher.option_size_fournie_plusieurs_fois")
        );
    }

    #[test]
    fn resolves_default_and_explicit_snapshot_dimensions() {
        assert_eq!(resolve_size(&[]).unwrap(), (WIN_W, WIN_H));
        assert_eq!(
            resolve_size(&["--size".to_owned(), "2560x1440".to_owned()]).unwrap(),
            (2560, 1440),
        );
    }

    #[test]
    fn rejects_missing_explicit_snapshot_dimensions() {
        assert!(resolve_size(&["--size".to_owned()]).is_err());
    }

    #[test]
    fn rejects_invalid_explicit_snapshot_dimensions_instead_of_silently_using_default() {
        let error = resolve_size(&["--size".to_owned(), "0x720".to_owned()]).unwrap_err();
        assert!(error.contains("--size"));
        assert!(error.contains("0x720"));
    }

    #[test]
    fn rejects_snapshot_dimensions_that_exceed_the_8k_pixel_budget() {
        assert_eq!(parse_size("7680x4320"), Some((7680, 4320)));
        assert_eq!(parse_size("7681x4320"), None);
        assert_eq!(parse_size("4294967295x1"), None);
        assert_eq!(parse_size("1x4294967295"), None);
    }

    #[test]
    fn rejects_invalid_or_zero_snapshot_dimensions() {
        for value in [
            "",
            "1280",
            "x720",
            "1280x",
            "0x720",
            "1280x0",
            "0x0",
            "-1x720",
            "wide x tall",
        ] {
            assert_eq!(
                parse_size(value),
                None,
                "invalid dimensions accepted: {value}"
            );
        }
    }
}
