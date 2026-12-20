//! Persistent account entry points: the sidebar account button, its dropdown,
//! the startup sign-in prompt and the own-profile page.
//!
//! Everything here is drawn with the same hand-painted primitives as the rest of
//! the launcher and only shows data the launcher really has (no invented stats).

use super::*;

/// Choices of the "ne plus me demander pendant" selector, in days (0 = always).
pub const SNOOZE_DAYS: [i64; 4] = [7, 14, 30, 0];

pub fn snooze_label(index: usize) -> &'static str {
    match SNOOZE_DAYS[index % SNOOZE_DAYS.len()] {
        7 => "account.7_jours",
        14 => "account.14_jours",
        30 => "account.30_jours",
        _ => "account.toujours",
    }
}

/// Up to two initials taken from a display name, handle or e-mail address.
pub fn initials(name: &str) -> String {
    let base = name.split('@').next().unwrap_or(name);
    let mut out = String::new();
    for part in base
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .take(2)
    {
        if let Some(c) = part.chars().next() {
            out.extend(c.to_uppercase());
        }
    }
    if out.is_empty() {
        out.push('?');
    }
    out
}

/// Round avatar: initials when signed in, a neutral silhouette otherwise.
pub fn avatar_circle(
    p: &mut Painter,
    cx: i32,
    cy: i32,
    r: i32,
    signed_in: bool,
    label: &str,
    open: bool,
) {
    if signed_in {
        p.circle(cx, cy, r, VIO_LO);
        p.circle(cx, cy, r - 2, ACT);
        let size = ((r as f32) * 0.75).max(11.0);
        p.text_center(cx - r, r * 2, cy - 11, 22, label, size, W::Semi, ACT_TXT);
    } else {
        p.circle(cx, cy, r, PANEL_HI);
        p.circle(cx, cy - r / 5, r * 3 / 10, SOFT);
        p.rrect(cx - r / 2, cy + r / 5, r, r * 2 / 5, r / 5, SOFT);
    }
    let ring = if open { VIO } else { alpha(Color::WHITE, 40) };
    p.rrect_line(cx - r, cy - r, r * 2, r * 2, r, ring);
}

/// Everything the dropdown and the profile need about the signed-in account.
pub struct AccountSummary<'a> {
    pub signed_in: bool,
    pub email: &'a str,
    pub profile: Option<&'a crate::account_client::SocialProfile>,
}

impl AccountSummary<'_> {
    pub fn name(&self) -> String {
        self.profile
            .and_then(|p| p.display_name.clone().filter(|n| !n.trim().is_empty()))
            .or_else(|| self.profile.map(|p| p.handle.clone()))
            .unwrap_or_else(|| self.email.to_owned())
    }
    pub fn initials(&self) -> String {
        initials(&self.name())
    }
}

/// Dropdown opening above the sidebar account button. `offset` is the page scroll, like in `remove_dialog`.
pub fn account_menu(p: &mut Painter, lay: &Layout, acc: &AccountSummary<'_>, offset: i32) {
    let compact = lay.side_w < 100;
    let (x, bottom) = if compact {
        (lay.side_w + 8, lay.h - 16)
    } else {
        (14, lay.h - 136)
    };
    let w = 260.min(lay.w - x - 12);
    let rows: Vec<(&str, Icon, Action, bool)> = if acc.signed_in {
        vec![
            (
                "account.mon_profil",
                Icon::Gem,
                Action::Go(Page::Profile),
                false,
            ),
            (
                "account.mon_compte",
                Icon::Gear,
                Action::OpenAccountSettings,
                false,
            ),
        ]
    } else {
        vec![
            (
                "app.se_connecter",
                Icon::Gem,
                Action::LoginPromptSignIn,
                false,
            ),
            (
                "account.creer_un_compte",
                Icon::Edit,
                Action::LoginPromptRegister,
                false,
            ),
        ]
    };
    let head_h = if acc.signed_in { 70 } else { 56 };
    let h = head_h + 8 + rows.len() as i32 * 42 + 8;
    let y = (offset + bottom - h).max(offset + 8);
    p.shadow(x, y, w, h, 16, 24, 150);
    p.rrect(x, y, w, h, 16, Color::rgb(0x17, 0x14, 0x21));
    p.rrect_line(x, y, w, h, 16, alpha(Color::WHITE, 30));
    if acc.signed_in {
        p.circle(x + 36, y + 35, 20, VIO_LO);
        p.circle(x + 36, y + 35, 18, ACT);
        p.text_center(
            x + 16,
            40,
            y + 25,
            20,
            &acc.initials(),
            13.0,
            W::Semi,
            ACT_TXT,
        );
        p.text_fit(x + 66, y + 17, 20, &acc.name(), 14.0, W::Semi, TXT, w - 82);
        let sub = match acc.profile {
            Some(profile) => format!("@{}", profile.handle),
            None => acc.email.to_owned(),
        };
        p.text_fit(x + 66, y + 38, 18, &sub, 11.5, W::Reg, MUT, w - 82);
    } else {
        p.text_fit(
            x + 18,
            y + 12,
            20,
            "account.pas_connecte",
            14.0,
            W::Semi,
            TXT,
            w - 36,
        );
        p.text_fit(
            x + 18,
            y + 32,
            18,
            "account.connecte_toi_pour_synchroniser_ton_profil",
            11.0,
            W::Reg,
            MUT,
            w - 36,
        );
    }
    p.fill(x + 12, y + head_h, w - 24, 1, alpha(Color::WHITE, 18));
    let mut ry = y + head_h + 8;
    for (label, icon, action, danger) in rows {
        let ink = if danger { RED } else { SOFT };
        let bg = Color::rgb(0x17, 0x14, 0x21);
        p.icon(icon, x + 20, ry + 12, 16, ink, bg);
        p.text(
            x + 46,
            ry + 10,
            22,
            label,
            13.0,
            W::Med,
            if danger { RED } else { TXT },
        );
        // The dropdown is visually positioned in the scrollable framebuffer
        // using `offset`, but it is a viewport overlay anchored to the fixed
        // sidebar. Register its hit region in screen coordinates and mark it
        // fixed so screen_rect does not clip it to the main content column.
        p.hit_with(
            x + 6,
            ry - offset,
            w - 12,
            40,
            10,
            action,
            true,
            if danger { Hover::Danger } else { Hover::Soft },
        );
        ry += 42;
    }
}

pub struct LoginPromptView {
    pub dont_ask: bool,
    pub snooze_index: usize,
}

/// Startup sign-in dialog. The caller blurs the page beneath it first.
pub fn login_prompt(p: &mut Painter, lay: &Layout, view: &LoginPromptView, offset: i32) {
    p.fill(0, 0, lay.side_w, lay.h, Color::rgba(5, 4, 9, 140));
    p.fill(
        lay.side_w,
        offset,
        lay.w - lay.side_w,
        lay.h,
        Color::rgba(5, 4, 9, 140),
    );
    let mw = 420.min(lay.w - 24);
    let mh = 346;
    // Centered on the whole window, not on the content column.
    let mx = (lay.w - mw) / 2;
    let my = offset + ((lay.h - mh) / 2).max(8);
    let bg = Color::rgb(0x17, 0x14, 0x21);
    p.shadow(mx, my, mw, mh, 20, 30, 170);
    p.rrect(mx, my, mw, mh, 20, bg);
    p.rrect_line(mx, my, mw, mh, 20, alpha(Color::WHITE, 28));
    icon_badge(p, mx + (mw - 56) / 2, my + 28, 56, Icon::Gem, VIO, ACT);
    p.text_center(mx, mw, my + 98, 28, "account.sign_in", 19.0, W::Semi, TXT);
    let bw = mw - 64;
    button(
        p,
        mx + 32,
        my + 148,
        Some(bw),
        "app.se_connecter",
        None,
        Btn::Primary,
        bg,
        Some(Action::LoginPromptSignIn),
    );
    button(
        p,
        mx + 32,
        my + 148 + BTN_H + 10,
        Some(bw),
        "account.creer_un_compte",
        None,
        Btn::Secondary,
        bg,
        Some(Action::LoginPromptRegister),
    );
    let sep = my + 148 + 2 * BTN_H + 26;
    p.fill(mx + 32, sep, bw, 1, alpha(Color::WHITE, 18));
    // Checkbox row.
    let ry = sep + 16;
    let box_bg = if view.dont_ask { VIO } else { PANEL_HI };
    p.rrect(mx + 32, ry + 2, 18, 18, 5, box_bg);
    if !view.dont_ask {
        p.rrect_line(mx + 32, ry + 2, 18, 18, 5, alpha(Color::WHITE, 60));
    } else {
        p.icon(Icon::Check, mx + 35, ry + 5, 12, VIO_DARK, VIO);
    }
    p.text(
        mx + 60,
        ry + 1,
        20,
        "account.ne_plus_me_demander_pendant",
        12.5,
        W::Reg,
        SOFT,
    );
    p.hit_with(
        mx + 26,
        ry - 2,
        bw - 110,
        26,
        8,
        Action::LoginPromptToggleSnooze,
        false,
        Hover::Soft,
    );
    let label = snooze_label(view.snooze_index);
    let sw = 92;
    let sx = mx + mw - 32 - sw;
    p.rrect(sx, ry - 2, sw, 28, 9, PANEL_HI);
    p.rrect_line(sx, ry - 2, sw, 28, 9, alpha(Color::WHITE, 40));
    p.text_center(sx, sw, ry + 3, 18, label, 12.0, W::Med, TXT);
    p.hit_with(
        sx,
        ry - 2,
        sw,
        28,
        9,
        Action::LoginPromptCycleSnooze,
        false,
        Hover::Glow,
    );
    // Dismiss without signing in.
    let ly = my + mh - 46;
    p.text_center(
        mx,
        mw,
        ly + 8,
        20,
        "account.plus_tard",
        12.5,
        W::Semi,
        FAINT,
    );
    p.hit_with(
        mx + mw / 2 - 60,
        ly,
        120,
        36,
        10,
        Action::LoginPromptLater,
        false,
        Hover::Soft,
    );
}

pub struct ProfileView<'a> {
    pub now: i64,
    pub gaming: Option<&'a crate::account_client::ProfileGaming>,
    pub account: AccountSummary<'a>,
    /// Full account state: the profile page hosts the add-friend controls.
    pub full: &'a AccountView<'a>,
    pub avatar: Option<&'a ghostengine::Texture>,
    pub banner: Option<&'a ghostengine::Texture>,
    pub game_count: usize,
    pub game_names: Vec<&'a str>,
    pub friends: &'a [crate::account_client::FriendSummary],
}

fn stat_card(p: &mut Painter, x: i32, y: i32, w: i32, value: &str, label: &str, muted: bool) {
    p.rrect(x, y, w, 76, 14, PANEL);
    p.rrect_line(x, y, w, 76, 14, LINE);
    p.text(
        x + 18,
        y + 12,
        32,
        value,
        24.0,
        W::Disp,
        if muted { FAINT } else { TXT },
    );
    p.text_fit(x + 18, y + 46, 18, label, 11.5, W::Med, MUT, w - 36);
}

fn section_title(p: &mut Painter, x: i32, y: i32, title: &str, note: &str) {
    p.text(x, y, 24, title, 16.0, W::Semi, TXT);
    if !note.is_empty() {
        let w = p.width(title, 16.0, W::Semi) as i32;
        p.text(x + w + 12, y + 4, 18, note, 11.5, W::Reg, FAINT);
    }
}

/// Own profile page. Shows only data the launcher really has; what the server
/// does not provide yet is displayed as an explicit empty state.
pub fn profile(p: &mut Painter, lay: &Layout, view: &ProfileView<'_>) -> i32 {
    let (mx, mw) = (lay.mx, lay.mw);
    if !view.account.signed_in {
        backdrop(p, lay);
        p.text(mx, 28, 42, "account.profil", 34.0, W::Disp, TXT);
        let y = 110;
        p.rrect(mx, y, mw, 190, 18, PANEL);
        p.rrect_line(mx, y, mw, 190, 18, LINE);
        p.text(
            mx + 28,
            y + 26,
            26,
            "account.tu_n_es_pas_connecte",
            18.0,
            W::Semi,
            TXT,
        );
        p.paragraph(
            mx + 28,
            y + 60,
            mw - 56,
            20,
            "account.sign_in_to_see_your",
            13.0,
            W::Reg,
            MUT,
            2,
        );
        button(
            p,
            mx + 28,
            y + 120,
            None,
            "app.se_connecter",
            None,
            Btn::Primary,
            PANEL,
            Some(Action::LoginPromptSignIn),
        );
        return y + 230;
    }
    let banner_h = 150;
    let by = 28;
    // Full-bleed cover: the banner fills the top of the page and melts into
    // the page background, like the library's game pages.
    let (hx, hw) = (lay.side_w, lay.w - lay.side_w);
    let hero_h = by + banner_h + 190;
    let top = p.accent_tint(90);
    p.gradient(
        hx,
        0,
        hw,
        hero_h,
        135.0,
        &[(0.0, top), (1.0, Color::rgb(0x1D, 0x19, 0x29))],
    );
    if let Some(texture) = view.banner {
        p.draw_profile_texture(texture, hx, 0, hw, hero_h);
    }
    p.gradient(
        hx,
        0,
        hw,
        hero_h,
        180.0,
        &[
            (0.0, Color::rgba(11, 10, 17, 30)),
            (0.35, Color::rgba(11, 10, 17, 70)),
            (0.60, Color::rgba(11, 10, 17, 150)),
            (0.80, Color::rgba(11, 10, 17, 225)),
            (1.0, Color::rgba(11, 10, 17, 255)),
        ],
    );
    // The page's own glow is laid over the cover so both melt together.
    backdrop(p, lay);
    // Avatar straddling the banner edge.
    let ar = 44;
    let ax = mx + 28 + ar;
    let ay = by + banner_h;
    p.circle(ax, ay, ar + 5, BG);
    if let Some(texture) = view.avatar {
        // The circular mask is applied while sampling, so no square corner
        // is ever painted over the banner or the page background.
        p.draw_profile_texture_circle(texture, ax - ar, ay - ar, ar * 2);
        p.rrect_line(
            ax - ar,
            ay - ar,
            ar * 2,
            ar * 2,
            ar,
            alpha(Color::WHITE, 42),
        );
    } else {
        p.circle(ax, ay, ar, VIO_LO);
        p.circle(ax, ay, ar - 3, ACT);
        p.text_center(
            ax - ar,
            ar * 2,
            ay - 16,
            32,
            &view.account.initials(),
            28.0,
            W::Semi,
            ACT_TXT,
        );
    }
    let compact = mw < 640;
    let name_x = mx + 28 + ar * 2 + 22;
    let name_y = by + banner_h + 14;
    p.text_fit(
        name_x,
        name_y,
        30,
        &view.account.name(),
        22.0,
        W::Semi,
        TXT,
        mw - (name_x - mx) - if compact { 0 } else { 190 },
    );
    let handle = match view.account.profile {
        Some(profile) => format!("@{}", profile.handle),
        None => view.account.email.to_owned(),
    };
    p.text_fit(
        name_x,
        name_y + 32,
        20,
        &handle,
        13.0,
        W::Reg,
        VIO_HI,
        mw - (name_x - mx),
    );
    if !compact {
        button(
            p,
            mx + mw - 170,
            name_y,
            Some(170),
            "account.modifier_le_profil",
            Some(Icon::Edit),
            Btn::Secondary,
            BG,
            Some(Action::Go(Page::ProfileEdit)),
        );
    }
    let mut y = by + banner_h + ar + 36;
    let bio = view.account.profile.map(|p| p.bio.trim()).unwrap_or("");
    if bio.is_empty() {
        p.text(
            mx,
            y,
            20,
            "account.aucune_bio_pour_l_instant",
            13.0,
            W::Reg,
            FAINT,
        );
        y += 30;
    } else {
        let lines = p.paragraph_height(mw.min(640), 20, bio, 13.5, W::Reg, 4);
        p.paragraph(mx, y, mw.min(640), 20, bio, 13.5, W::Reg, SOFT, 4);
        y += lines + 12;
    }
    if compact {
        button(
            p,
            mx,
            y,
            None,
            "account.modifier_le_profil",
            Some(Icon::Edit),
            Btn::Secondary,
            BG,
            Some(Action::Go(Page::ProfileEdit)),
        );
        y += BTN_H + 10;
        y += BTN_H + 16;
    }
    y += 10;
    // Stats come from the synced game activity; they stay "—" until it is loaded.
    let cols = if mw >= 640 { 4 } else { 2 };
    let gap = 14;
    let cw = (mw - gap * (cols - 1)) / cols;
    let (hours, played, trophies) = gaming_figures(view.gaming);
    let friends = view.friends.len().to_string();
    let cards: [(&str, &str, bool); 4] = [
        (&hours, "account.temps_de_jeu", view.gaming.is_none()),
        (
            &played,
            "account.jeux_joues_avec_amethys",
            view.gaming.is_none(),
        ),
        (&trophies, "account.succes_debloques", view.gaming.is_none()),
        (&friends, "account.amis", false),
    ];
    for (i, (value, label, muted)) in cards.iter().enumerate() {
        let col = i as i32 % cols;
        let row = i as i32 / cols;
        stat_card(
            p,
            mx + col * (cw + gap),
            y + row * 90,
            cw,
            value,
            label,
            *muted,
        );
    }
    y += ((4 + cols - 1) / cols) * 90 + 16;
    // Library preview.
    section_title(
        p,
        mx,
        y,
        "account.library",
        "account.visible_uniquement_par_toi_pour_l",
    );
    y += 38;
    if view.game_names.is_empty() {
        p.rrect(mx, y, mw, 70, 14, PANEL);
        p.rrect_line(mx, y, mw, 70, 14, LINE);
        p.text(
            mx + 20,
            y + 24,
            22,
            "account.no_games_yet",
            13.0,
            W::Reg,
            MUT,
        );
        y += 86;
    } else {
        let tile_w = 120;
        let per_row = ((mw + 14) / (tile_w + 14)).max(1);
        for (i, name) in view.game_names.iter().take(per_row as usize).enumerate() {
            let tx = mx + i as i32 * (tile_w + 14);
            p.placeholder_cover(name, tx, y, tile_w, 160);
            let shown = p.ellipsize(name, 12.0, W::Med, tile_w);
            p.text(tx, y + 168, 18, &shown, 12.0, W::Med, SOFT);
        }
        y += 200;
    }
    // Activity and achievements synced with the account.
    match view.gaming {
        Some(gaming) => y = gaming_lists(p, mx, mw, y, gaming, view.now),
        None => {
            section_title(p, mx, y, "account.activite_recente", "");
            y += 38;
            y += empty_panel(p, mx, y, mw, "account.chargement_de_ton_activite_de_jeu");
        }
    }
    // Friends.
    section_title(p, mx, y, "account.amis", &format!("{}", view.friends.len()));
    y += 38;
    if view.account.signed_in {
        let pending = view.full.friend_requests.iter().filter(|r| !r.requested_by_me).count();
        let label = if pending > 0 {
            crate::locale::tf("account.manage_friends_n", &[("n1", &pending.to_string())])
        } else {
            "account.manage_friends".to_owned()
        };
        button(
            p,
            mx,
            y,
            None,
            &label,
            None,
            Btn::Secondary,
            BG,
            Some(Action::Go(Page::Friends)),
        );
        y += BTN_H + 14;
    }
    if view.friends.is_empty() {
        p.rrect(mx, y, mw, 70, 14, PANEL);
        p.rrect_line(mx, y, mw, 70, 14, LINE);
        p.text(
            mx + 20,
            y + 24,
            22,
            "account.aucun_ami_pour_l_instant_ajoute",
            13.0,
            W::Reg,
            MUT,
        );
        y += 86;
    } else {
        for (friend_index, friend) in view.friends.iter().enumerate().take(8) {
            let name = friend
                .display_name
                .clone()
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| friend.handle.clone());
            p.rrect(mx, y, mw, 56, 14, PANEL);
            p.rrect_line(mx, y, mw, 56, 14, LINE);
            p.circle(mx + 32, y + 28, 18, ACT);
            p.text_center(
                mx + 14,
                36,
                y + 18,
                20,
                &initials(&name),
                12.0,
                W::Semi,
                ACT_TXT,
            );
            p.text_fit(mx + 62, y + 10, 20, &name, 13.5, W::Semi, TXT, mw - 80);
            p.text_fit(
                mx + 62,
                y + 31,
                16,
                &format!("@{}", friend.handle),
                11.5,
                W::Reg,
                MUT,
                mw - 80,
            );
            p.hit(
                mx,
                y,
                mw,
                56,
                14,
                Action::OpenFriendProfile(friend_index),
                false,
            );
            y += 64;
        }
    }
    y + 40
}

/// "6 h 12" or "35 min".
fn duration_label(seconds: i64) -> String {
    let minutes = seconds.max(0) / 60;
    if minutes >= 60 {
        format!("{} h {:02}", minutes / 60, minutes % 60)
    } else {
        crate::locale::tf("account.min", &[("minutes", &(minutes).to_string())])
    }
}

/// Relative date in French, from two Unix timestamps.
pub(super) fn ago_label(now: i64, then: i64) -> String {
    let days = (now - then).max(0) / 86_400;
    match days {
        0 => "account.aujourd_hui".to_owned(),
        1 => "account.hier".to_owned(),
        2..=6 => crate::locale::tf("account.il_y_a_jours", &[("days", &(days).to_string())]),
        7..=59 => crate::locale::tf(
            "account.il_y_a_semaines",
            &[("n1", &(days / 7).to_string())],
        ),
        _ => crate::locale::tf("account.il_y_a_mois", &[("n1", &(days / 30).to_string())]),
    }
}

fn unlocked(a: &crate::account_client::GameAchievementEntry) -> bool {
    a.unlocked_at_unix.is_some()
}

/// Four figures shared by both profile pages. `None` means "not available".
fn gaming_figures(
    gaming: Option<&crate::account_client::ProfileGaming>,
) -> (String, String, String) {
    match gaming {
        Some(g) => (
            duration_label(g.game_activity.iter().map(|e| e.total_play_seconds).sum()),
            g.game_activity.len().to_string(),
            g.achievements
                .iter()
                .filter(|a| unlocked(a))
                .count()
                .to_string(),
        ),
        None => ("—".to_owned(), "—".to_owned(), "—".to_owned()),
    }
}

fn empty_panel(p: &mut Painter, x: i32, y: i32, w: i32, text: &str) -> i32 {
    p.rrect(x, y, w, 62, 14, PANEL);
    p.rrect_line(x, y, w, 62, 14, LINE);
    p.text_fit(x + 20, y + 20, 22, text, 13.0, W::Reg, MUT, w - 40);
    78
}

/// "Activité récente" and "Succès récents", drawn from real synced data.
fn gaming_lists(
    p: &mut Painter,
    mx: i32,
    mw: i32,
    mut y: i32,
    gaming: &crate::account_client::ProfileGaming,
    now: i64,
) -> i32 {
    section_title(p, mx, y, "account.activite_recente", "");
    y += 38;
    let mut activity: Vec<_> = gaming.game_activity.iter().collect();
    activity.sort_by_key(|e| std::cmp::Reverse(e.last_played_at_unix.unwrap_or(0)));
    if activity.is_empty() {
        y += empty_panel(
            p,
            mx,
            y,
            mw,
            "account.aucune_activite_enregistree_pour_l_instant",
        );
    }
    for entry in activity.into_iter().take(5) {
        p.rrect(mx, y, mw, 52, 14, PANEL);
        p.rrect_line(mx, y, mw, 52, 14, LINE);
        let mut right = duration_label(entry.total_play_seconds);
        if let Some(last) = entry.last_played_at_unix {
            right = format!("{} · {}", ago_label(now, last), right);
        }
        let rw = p.width(&right, 12.0, W::Reg) as i32;
        p.text_fit(
            mx + 20,
            y + 15,
            22,
            &entry.game_title,
            13.5,
            W::Semi,
            TXT,
            mw - rw - 60,
        );
        p.text(mx + mw - 20 - rw, y + 17, 18, &right, 12.0, W::Reg, MUT);
        y += 60;
    }
    y += 12;
    section_title(p, mx, y, "account.succes_recents", "");
    y += 38;
    let mut done: Vec<_> = gaming.achievements.iter().filter(|a| unlocked(a)).collect();
    done.sort_by_key(|a| std::cmp::Reverse(a.unlocked_at_unix.unwrap_or(0)));
    if done.is_empty() {
        y += empty_panel(p, mx, y, mw, "account.aucun_succes_debloque_pour_l_instant");
    }
    for entry in done.into_iter().take(5) {
        p.rrect(mx, y, mw, 52, 14, PANEL);
        p.rrect_line(mx, y, mw, 52, 14, LINE);
        let right = entry
            .unlocked_at_unix
            .map(|t| ago_label(now, t))
            .unwrap_or_default();
        let rw = p.width(&right, 12.0, W::Reg) as i32;
        p.text_fit(
            mx + 20,
            y + 15,
            22,
            &entry.title,
            13.5,
            W::Semi,
            TXT,
            mw - rw - 60,
        );
        p.text(mx + mw - 20 - rw, y + 17, 18, &right, 12.0, W::Reg, MUT);
        y += 60;
    }
    y + 12
}

/// State of the other-account profile page.
#[allow(clippy::large_enum_variant)]
pub enum OtherProfile {
    Loading,
    /// Private, friends-only or unknown: the server deliberately does not say which.
    Unavailable,
    Visible {
        profile: crate::account_client::SocialProfile,
        gaming: Option<crate::account_client::ProfileGaming>,
    },
}

pub struct OtherProfileView<'a> {
    pub now: i64,
    pub handle: &'a str,
    pub state: &'a OtherProfile,
    pub signed_in: bool,
    pub is_friend: bool,
}

/// Another account's profile. Shows only what the server returned.
pub fn other_profile(p: &mut Painter, lay: &Layout, view: &OtherProfileView<'_>) -> i32 {
    backdrop(p, lay);
    let (mx, mw) = (lay.mx, lay.mw);
    button(
        p,
        mx,
        24,
        None,
        "account.retour_a_mon_profil",
        None,
        Btn::Secondary,
        BG,
        Some(Action::Go(Page::Profile)),
    );
    let by = 24 + BTN_H + 16;
    match view.state {
        OtherProfile::Loading => {
            p.text(
                mx,
                by + 20,
                24,
                "account.chargement_du_profil",
                15.0,
                W::Reg,
                MUT,
            );
            by + 80
        }
        OtherProfile::Unavailable => {
            let h = if view.signed_in { 200 } else { 150 };
            p.rrect(mx, by, mw, h, 18, PANEL);
            p.rrect_line(mx, by, mw, h, 18, LINE);
            p.text(
                mx + 28,
                by + 24,
                26,
                &format!("@{}", view.handle),
                18.0,
                W::Semi,
                VIO_HI,
            );
            p.text(
                mx + 28,
                by + 58,
                24,
                "account.profil_indisponible",
                16.0,
                W::Semi,
                TXT,
            );
            p.paragraph(
                mx + 28,
                by + 88,
                mw - 56,
                19,
                "account.ce_profil_est_prive_reserve_a",
                12.5,
                W::Reg,
                MUT,
                3,
            );
            if view.signed_in {
                button(
                    p,
                    mx + 28,
                    by + 140,
                    None,
                    "account.envoyer_une_demande_d_ami",
                    None,
                    Btn::Primary,
                    PANEL,
                    Some(Action::ProfileRequestFriend),
                );
            }
            by + h + 40
        }
        OtherProfile::Visible { profile, gaming } => {
            let banner_h = 130;
            let top = p.accent_tint(90);
            p.gradient_rrect(
                mx,
                by,
                mw,
                banner_h,
                20,
                135.0,
                &[(0.0, top), (1.0, Color::rgb(0x1D, 0x19, 0x29))],
                BG,
            );
            p.rrect_line(mx, by, mw, banner_h, 20, alpha(Color::WHITE, 24));
            let ar = 40;
            let ax = mx + 28 + ar;
            let ay = by + banner_h;
            p.circle(ax, ay, ar + 5, BG);
            p.circle(ax, ay, ar, VIO_LO);
            p.circle(ax, ay, ar - 3, ACT);
            let name = profile
                .display_name
                .clone()
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| profile.handle.clone());
            p.text_center(
                ax - ar,
                ar * 2,
                ay - 15,
                30,
                &initials(&name),
                26.0,
                W::Semi,
                ACT_TXT,
            );
            let name_x = mx + 28 + ar * 2 + 22;
            let name_y = by + banner_h + 14;
            let btn_w = 190;
            p.text_fit(
                name_x,
                name_y,
                30,
                &name,
                22.0,
                W::Semi,
                TXT,
                mw - (name_x - mx) - btn_w - 12,
            );
            p.text_fit(
                name_x,
                name_y + 32,
                20,
                &format!("@{}", profile.handle),
                13.0,
                W::Reg,
                VIO_HI,
                mw - (name_x - mx),
            );
            if view.signed_in {
                let (label, action) = if view.is_friend {
                    ("account.retirer_l_ami", Action::ProfileRemoveFriend)
                } else {
                    ("account.ajouter_en_ami", Action::ProfileRequestFriend)
                };
                button(
                    p,
                    mx + mw - btn_w,
                    name_y,
                    Some(btn_w),
                    label,
                    None,
                    if view.is_friend {
                        Btn::Secondary
                    } else {
                        Btn::Primary
                    },
                    BG,
                    Some(action),
                );
            }
            let mut y = by + banner_h + ar + 36;
            let bio = profile.bio.trim();
            if !bio.is_empty() {
                let lines = p.paragraph_height(mw.min(640), 20, bio, 13.5, W::Reg, 4);
                p.paragraph(mx, y, mw.min(640), 20, bio, 13.5, W::Reg, SOFT, 4);
                y += lines + 12;
            }
            y += 10;
            match gaming {
                Some(g) => {
                    let (hours, played, trophies) = gaming_figures(Some(g));
                    let gap = 14;
                    let cw = (mw - gap * 2) / 3;
                    stat_card(p, mx, y, cw, &hours, "account.temps_de_jeu", false);
                    stat_card(
                        p,
                        mx + cw + gap,
                        y,
                        cw,
                        &played,
                        "account.jeux_joues_avec_amethys",
                        false,
                    );
                    stat_card(
                        p,
                        mx + 2 * (cw + gap),
                        y,
                        cw,
                        &trophies,
                        "account.succes_debloques",
                        false,
                    );
                    y += 100;
                    y = gaming_lists(p, mx, mw, y, g, view.now);
                }
                None => {
                    y += empty_panel(p, mx, y, mw, "account.activite_de_jeu_non_partagee");
                }
            }
            y + 40
        }
    }
}
