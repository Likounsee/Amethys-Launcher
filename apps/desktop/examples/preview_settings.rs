//! Renders the settings page headlessly to PNG files (local preview tool).
//!
//! `cargo run --example preview_settings --no-default-features -- <out_dir> [category] [width] [height] [lang]`

use amethys_desktop::account_client::{
    FriendRequestSummary, FriendSummary, PasskeyFactor, SessionSummary, SocialProfile,
};
use amethys_desktop::gfx::{save_png, Fonts, Painter};
use amethys_desktop::pages::{self, AccountStage, AccountView, Layout, SettingsView};
use ghostengine::{Color, Texture};

/// Non-square test portrait with bright, saturated corners: any square leak
/// outside a circular mask would be obvious against the dark page.
fn avatar_texture() -> Texture {
    let (w, h) = (640_u32, 480_u32);
    let mut pixels = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        for x in 0..w {
            let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
            let checker = ((x / 40 + y / 40) % 2) as f32;
            let r = (255.0 * (0.25 + 0.75 * fx)) as u8;
            let g = (255.0 * (0.9 - 0.6 * fy) + checker * 30.0).min(255.0) as u8;
            let b = (255.0 * (0.3 + 0.5 * (1.0 - fx))) as u8;
            // Face-like disc so the crop is visible.
            let (dx, dy) = (fx - 0.5, fy - 0.5);
            if dx * dx + dy * dy < 0.045 {
                pixels.push(Color::rgb(250, 215, 170));
            } else {
                pixels.push(Color::rgb(r, g, b));
            }
        }
    }
    Texture::new(w, h, pixels).expect("avatar texture")
}

fn banner_texture() -> Texture {
    let (w, h) = (1500_u32, 360_u32);
    let mut pixels = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        for x in 0..w {
            let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
            let wave = ((fx * 9.0).sin() * 0.5 + 0.5) * 0.4;
            let r = (40.0 + 180.0 * fx) as u8;
            let g = (60.0 + 120.0 * (fy + wave).min(1.0)) as u8;
            let b = (160.0 + 80.0 * (1.0 - fx)) as u8;
            pixels.push(Color::rgb(r, g, b));
        }
    }
    Texture::new(w, h, pixels).expect("banner texture")
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let out = std::path::PathBuf::from(args.get(1).expect("output dir"));
    let category: usize = args.get(2).and_then(|v| v.parse().ok()).unwrap_or(3);
    let win_w: i32 = args.get(3).and_then(|v| v.parse().ok()).unwrap_or(1280);
    let win_h: i32 = args.get(4).and_then(|v| v.parse().ok()).unwrap_or(800);
    let lang = args.get(5).map_or("fr-FR", String::as_str);
    let with_images = !std::env::var("NO_IMAGES").is_ok_and(|v| v == "1");
    std::fs::create_dir_all(&out).expect("create output dir");

    let fonts = Fonts::load(std::path::Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/assets/fonts"
    )))
    .expect("fonts");
    let locale = amethys_desktop::locale::locale_index(lang).expect("locale");
    amethys_desktop::locale::set_current(locale);
    let lay = Layout::new(win_w, win_h);

    let avatar = avatar_texture();
    let banner = banner_texture();
    let profile = SocialProfile {
        handle: "Likounsee".into(),
        display_name: None,
        bio: "Développeur d'Amethys Launcher.".into(),
        avatar_asset_key: with_images.then(|| "avatar".to_owned()),
        banner_asset_key: with_images.then(|| "banner".to_owned()),
        profile_visibility: "public".into(),
        activity_visibility: "friends".into(),
        show_presence: true,
        show_game_activity: true,
        created_at_unix: 1_764_000_000,
        updated_at_unix: 1_766_000_000,
    };
    let factors = vec![("f1".to_owned(), "Authenticator".to_owned())];
    let passkeys = vec![PasskeyFactor {
        id: "p1".into(),
        display_name: "Windows Hello".into(),
        created_at_unix: 1_765_000_000,
    }];
    let sessions = vec![
        SessionSummary {
            session_id: "s1".into(),
            device_name: Some("PC-Gaming".into()),
            created_at_unix: 1_765_000_000,
            last_seen_at_unix: 1_766_100_000,
            refresh_expires_at_unix: 1_790_000_000,
            is_current: true,
        },
        SessionSummary {
            session_id: "s2".into(),
            device_name: Some("Portable".into()),
            created_at_unix: 1_764_000_000,
            last_seen_at_unix: 1_765_000_000,
            refresh_expires_at_unix: 1_790_000_000,
            is_current: false,
        },
    ];
    let friends = vec![
        FriendSummary {
            handle: "NovaByte".into(),
            display_name: None,
            since_unix: 1_765_500_000,
        },
        FriendSummary {
            handle: "PixelRider".into(),
            display_name: None,
            since_unix: 1_765_900_000,
        },
    ];
    let requests = vec![
        FriendRequestSummary {
            handle: "LunarFox".into(),
            display_name: None,
            requested_at_unix: 1_766_000_000,
            requested_by_me: false,
        },
        FriendRequestSummary {
            handle: "EchoStorm".into(),
            display_name: None,
            requested_at_unix: 1_766_000_000,
            requested_by_me: true,
        },
    ];
    let account = AccountView {
        stage: AccountStage::SignedIn,
        registration_step: 0,
        register_display_name: "",
        register_first_name: "",
        register_last_name: "",
        register_age_band: "",
        register_handle: "",
        handle_available: None,
        handle_suggestions: &[],
        password_confirmation_present: false,
        passwords_match: None,
        email: "likounsee@gmail.com",
        remember_me: true,
        password: "",
        confirmation: "",
        proof: "",
        code: "",
        password_visible: false,
        password_present: false,
        proof_present: false,
        focused: None,
        totp_uri: None,
        onboarding_available: false,
        status: if std::env::var("STATUS").is_ok() {
            Some("Profil Amethys enregistré.")
        } else {
            None
        },
        error: None,
        loading: false,
        factors: &factors,
        passkeys: &passkeys,
        selected_factor: 0,
        sessions: &sessions,
        social_profile: Some(&profile),
        social_handle: "Likounsee",
        social_bio: "Développeur d'Amethys Launcher.",
        friend_handle: "",
        friends: &friends,
        friend_requests: &requests,
        profile_visibility: "public",
        activity_visibility: "friends",
        show_presence: true,
        show_game_activity: true,
        mfa_fresh: std::env::var("FRESH").is_ok(),
        passkey_available: false,
        recovery_available: false,
        recovery_codes: &[],
        avatar: with_images.then_some(&avatar),
        banner: with_images.then_some(&banner),
        now: 1_766_200_000,
    };
    let settings = SettingsView {
        selected_category: category.min(3),
        library_sort: 0,
        startup_page: 0,
        close_after_launch: false,
        keep_agent_running_on_close: false,
        confirm_before_remove: true,
        notifications_enabled: true,
        accent_color: 0xB59BFF,
        accent_hex: "B59BFF".into(),
        accent_hex_focused: false,
        custom_colors: [0; 8],
        custom_color_count: 0,
        language_locale: locale,
        currency_index: 0,
        language_menu_open: false,
        currency_menu_open: false,
        update_status: "Amethys est à jour.".into(),
        update_version: None,
        update_busy: false,
        update_available: false,
        update_downloaded: false,
    };

    let buf_h = 4200_u32;
    let mut p = Painter::new(win_w as u32, buf_h, &fonts)
        .with_scale(lay.scale)
        .with_accent(0xB59BFF)
        .with_locale(locale);
    let bottom = if category == 98 {
        {
            pages::friends_drawer(&mut p, &lay, &account, 0, true);
            lay.h
        }
    } else if category == 97 {
        let view = pages::account_ui::ProfileView {
            now: 1_766_500_000,
            gaming: None,
            account: pages::account_ui::AccountSummary {
                signed_in: true,
                email: "likounsee@gmail.com",
                profile: Some(&profile),
            },
            avatar: with_images.then_some(&avatar),
            banner: with_images.then_some(&banner),
            game_count: 0,
            game_names: Vec::new(),
            friends: &friends,
        };
        pages::account_ui::profile(&mut p, &lay, &view)
    } else if category == 99 {
        pages::profile_edit_page(&mut p, &lay, &account)
    } else {
        pages::settings(&mut p, &lay, &settings, &account)
    };
    // The category list is a pinned overlay in the app: composite it the same way.
    if category < 97 {
        if let Some((nx, ny, nw, nh)) = pages::settings_nav_pinned(&lay) {
            let px = |value: i32| (value as f32 * lay.scale).round() as i32;
            let (x0, y0) = (px(nx), px(ny));
            let (w0, h0) = (px(nx + nw) - x0, px(ny + nh) - y0);
            let mut nav = Painter::new(w0 as u32, h0 as u32, &fonts)
                .with_scale(lay.scale)
                .with_accent(0xB59BFF)
                .with_locale(locale);
            for row in 0..h0 {
                for col in 0..w0 {
                    if let Some(pixel) = p.fb.get_pixel((x0 + col) as u32, (y0 + row) as u32) {
                        nav.fb.set_pixel(col as u32, row as u32, pixel);
                    }
                }
            }
            pages::settings_nav_overlay(&mut nav, category);
            for row in 0..h0 {
                for col in 0..w0 {
                    if let Some(pixel) = nav.fb.get_pixel(col as u32, row as u32) {
                        p.fb.set_pixel((x0 + col) as u32, (y0 + row) as u32, pixel);
                    }
                }
            }
        }
    }
    let height = ((bottom as f32 * lay.scale) as u32 + 8).min(buf_h);
    let name = format!("settings_cat{category}_{win_w}x{win_h}_{lang}.png");
    let path = out.join(&name);
    save_png(&p.fb, height.max(win_h as u32), &path).expect("save png");
    println!(
        "{} (page height {bottom}, saved {height}px)",
        path.display()
    );
}
