//! Persistent account entry points: the fixed top-right badge, its dropdown,
//! the startup sign-in prompt and the own-profile page.
//!
//! Everything here is drawn with the same hand-painted primitives as the rest of
//! the launcher and only shows data the launcher really has (no invented stats).

use super::*;

/// Logical size of the round badge in the top-right corner.
pub const BADGE: i32 = 40;
const BADGE_MARGIN: i32 = 16;
const BADGE_TOP: i32 = 14;
/// Choices of the "ne plus me demander pendant" selector, in days (0 = always).
pub const SNOOZE_DAYS: [i64; 4] = [7, 14, 30, 0];

pub fn snooze_label(index: usize) -> &'static str {
    match SNOOZE_DAYS[index % SNOOZE_DAYS.len()] {
        7 => "7 jours",
        14 => "14 jours",
        30 => "30 jours",
        _ => "Toujours",
    }
}

/// Logical top-left corner of the badge.
pub fn badge_origin(lay: &Layout) -> (i32, i32) {
    (lay.w - BADGE_MARGIN - BADGE, BADGE_TOP)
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

/// Registers the fixed hit region of the badge (screen coordinates).
pub fn badge_hit(p: &mut Painter, lay: &Layout) {
    let (x, y) = badge_origin(lay);
    p.hit_with(
        x,
        y,
        BADGE,
        BADGE,
        BADGE / 2,
        Action::ToggleAccountMenu,
        true,
        Hover::Glow,
    );
}

/// Draws the badge at logical (x, y). Used on a small overlay painter every frame.
pub fn draw_badge(p: &mut Painter, x: i32, y: i32, signed_in: bool, label: &str, open: bool) {
    p.shadow(x, y, BADGE, BADGE, BADGE / 2, 10, 120);
    let cx = x + BADGE / 2;
    let cy = y + BADGE / 2;
    if signed_in {
        p.circle(cx, cy, BADGE / 2, VIO_LO);
        p.circle(cx, cy, BADGE / 2 - 2, ACT);
        p.text_center(x, BADGE, y + 9, 22, label, 14.0, W::Semi, ACT_TXT);
    } else {
        p.circle(cx, cy, BADGE / 2, PANEL_HI);
        // Generic silhouette: head and shoulders.
        p.circle(cx, cy - 4, 6, SOFT);
        p.rrect(cx - 9, cy + 4, 18, 8, 4, SOFT);
    }
    let ring = if open { VIO } else { alpha(Color::WHITE, 40) };
    p.rrect_line(x, y, BADGE, BADGE, BADGE / 2, ring);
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

/// Dropdown under the badge. `offset` is the page scroll, like in `remove_dialog`.
pub fn account_menu(p: &mut Painter, lay: &Layout, acc: &AccountSummary<'_>, offset: i32) {
    let w = 260.min(lay.w - 24);
    let x = lay.w - BADGE_MARGIN - w;
    let y = offset + BADGE_TOP + BADGE + 10;
    let rows: Vec<(&str, Icon, Action, bool)> = if acc.signed_in {
        vec![
            ("Mon profil", Icon::Gem, Action::Go(Page::Profile), false),
            (
                "Compte et sécurité",
                Icon::Gear,
                Action::OpenAccountSettings,
                false,
            ),
            ("Se déconnecter", Icon::Close, Action::AccountLogout, true),
        ]
    } else {
        vec![
            ("Se connecter", Icon::Gem, Action::LoginPromptSignIn, false),
            (
                "Créer un compte",
                Icon::Edit,
                Action::LoginPromptRegister,
                false,
            ),
        ]
    };
    let head_h = if acc.signed_in { 70 } else { 56 };
    let h = head_h + 8 + rows.len() as i32 * 42 + 8;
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
            "Pas connecté",
            14.0,
            W::Semi,
            TXT,
            w - 36,
        );
        p.text_fit(
            x + 18,
            y + 32,
            18,
            "Connecte-toi pour synchroniser ton profil.",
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
        p.hit_with(
            x + 6,
            ry,
            w - 12,
            40,
            10,
            action,
            false,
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
    let mh = 388;
    // Centered on the whole window, not on the content column.
    let mx = (lay.w - mw) / 2;
    let my = offset + ((lay.h - mh) / 2).max(8);
    let bg = Color::rgb(0x17, 0x14, 0x21);
    p.shadow(mx, my, mw, mh, 20, 30, 170);
    p.rrect(mx, my, mw, mh, 20, bg);
    p.rrect_line(mx, my, mw, mh, 20, alpha(Color::WHITE, 28));
    icon_badge(p, mx + (mw - 56) / 2, my + 28, 56, Icon::Gem, VIO, ACT);
    p.text_center(
        mx,
        mw,
        my + 98,
        28,
        "Connecte-toi à Amethys",
        19.0,
        W::Semi,
        TXT,
    );
    p.paragraph(
        mx + 32,
        my + 132,
        mw - 64,
        19,
        "Synchronise ta bibliothèque, ton profil et tes amis sur tous tes appareils.",
        12.5,
        W::Reg,
        MUT,
        2,
    );
    let bw = mw - 64;
    button(
        p,
        mx + 32,
        my + 182,
        Some(bw),
        "Se connecter",
        None,
        Btn::Primary,
        bg,
        Some(Action::LoginPromptSignIn),
    );
    button(
        p,
        mx + 32,
        my + 182 + BTN_H + 10,
        Some(bw),
        "Créer un compte",
        None,
        Btn::Secondary,
        bg,
        Some(Action::LoginPromptRegister),
    );
    let sep = my + 182 + 2 * BTN_H + 26;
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
        "Ne plus me demander pendant",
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
    p.text_center(mx, mw, ly + 8, 20, "Plus tard", 12.5, W::Semi, FAINT);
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
    backdrop(p, lay);
    let (mx, mw) = (lay.mx, lay.mw);
    if !view.account.signed_in {
        p.text(mx, 28, 42, "Profil", 34.0, W::Disp, TXT);
        let y = 110;
        p.rrect(mx, y, mw, 190, 18, PANEL);
        p.rrect_line(mx, y, mw, 190, 18, LINE);
        p.text(
            mx + 28,
            y + 26,
            26,
            "Tu n'es pas connecté",
            18.0,
            W::Semi,
            TXT,
        );
        p.paragraph(
            mx + 28,
            y + 60,
            mw - 56,
            20,
            "Connecte-toi pour retrouver ton profil, tes amis et tes jeux.",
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
            "Se connecter",
            None,
            Btn::Primary,
            PANEL,
            Some(Action::LoginPromptSignIn),
        );
        return y + 230;
    }
    let banner_h = 150;
    let by = 28;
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
    // Avatar straddling the banner edge.
    let ar = 44;
    let ax = mx + 28 + ar;
    let ay = by + banner_h;
    p.circle(ax, ay, ar + 5, BG);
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
            "Modifier le profil",
            Some(Icon::Edit),
            Btn::Secondary,
            BG,
            Some(Action::OpenAccountSettings),
        );
    }
    let mut y = by + banner_h + ar + 36;
    let bio = view.account.profile.map(|p| p.bio.trim()).unwrap_or("");
    if bio.is_empty() {
        p.text(mx, y, 20, "Aucune bio pour l'instant.", 13.0, W::Reg, FAINT);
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
            "Modifier le profil",
            Some(Icon::Edit),
            Btn::Secondary,
            BG,
            Some(Action::OpenAccountSettings),
        );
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
        (&hours, "Temps de jeu", view.gaming.is_none()),
        (&played, "Jeux joués avec Amethys", view.gaming.is_none()),
        (&trophies, "Succès débloqués", view.gaming.is_none()),
        (&friends, "Amis", false),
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
        "Bibliothèque",
        "visible uniquement par toi pour l'instant",
    );
    y += 38;
    if view.game_names.is_empty() {
        p.rrect(mx, y, mw, 70, 14, PANEL);
        p.rrect_line(mx, y, mw, 70, 14, LINE);
        p.text(
            mx + 20,
            y + 24,
            22,
            "Ajoute des jeux à ta bibliothèque pour les voir ici.",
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
            section_title(p, mx, y, "Activité récente", "");
            y += 38;
            y += empty_panel(p, mx, y, mw, "Chargement de ton activité de jeu…");
        }
    }
    // Friends.
    section_title(p, mx, y, "Amis", &format!("{}", view.friends.len()));
    y += 38;
    if view.friends.is_empty() {
        p.rrect(mx, y, mw, 70, 14, PANEL);
        p.rrect_line(mx, y, mw, 70, 14, LINE);
        p.text(
            mx + 20,
            y + 24,
            22,
            "Aucun ami pour l'instant. Ajoute-en depuis Paramètres, Compte.",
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
        format!("{minutes} min")
    }
}

/// Relative date in French, from two Unix timestamps.
fn ago_label(now: i64, then: i64) -> String {
    let days = (now - then).max(0) / 86_400;
    match days {
        0 => "Aujourd'hui".to_owned(),
        1 => "Hier".to_owned(),
        2..=6 => format!("Il y a {days} jours"),
        7..=59 => format!("Il y a {} sem.", days / 7),
        _ => format!("Il y a {} mois", days / 30),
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
    section_title(p, mx, y, "Activité récente", "");
    y += 38;
    let mut activity: Vec<_> = gaming.game_activity.iter().collect();
    activity.sort_by_key(|e| std::cmp::Reverse(e.last_played_at_unix.unwrap_or(0)));
    if activity.is_empty() {
        y += empty_panel(p, mx, y, mw, "Aucune activité enregistrée pour l'instant.");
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
    section_title(p, mx, y, "Succès récents", "");
    y += 38;
    let mut done: Vec<_> = gaming.achievements.iter().filter(|a| unlocked(a)).collect();
    done.sort_by_key(|a| std::cmp::Reverse(a.unlocked_at_unix.unwrap_or(0)));
    if done.is_empty() {
        y += empty_panel(p, mx, y, mw, "Aucun succès débloqué pour l'instant.");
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
        "Retour à mon profil",
        None,
        Btn::Secondary,
        BG,
        Some(Action::Go(Page::Profile)),
    );
    let by = 24 + BTN_H + 16;
    match view.state {
        OtherProfile::Loading => {
            p.text(mx, by + 20, 24, "Chargement du profil…", 15.0, W::Reg, MUT);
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
                "Profil indisponible",
                16.0,
                W::Semi,
                TXT,
            );
            p.paragraph(
                mx + 28,
                by + 88,
                mw - 56,
                19,
                "Ce profil est privé, réservé à ses amis, ou n'existe pas. Amethys ne fait pas la différence, pour protéger les comptes.",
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
                    "Envoyer une demande d'ami",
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
                    ("Retirer l'ami", Action::ProfileRemoveFriend)
                } else {
                    ("Ajouter en ami", Action::ProfileRequestFriend)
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
                    stat_card(p, mx, y, cw, &hours, "Temps de jeu", false);
                    stat_card(
                        p,
                        mx + cw + gap,
                        y,
                        cw,
                        &played,
                        "Jeux joués avec Amethys",
                        false,
                    );
                    stat_card(
                        p,
                        mx + 2 * (cw + gap),
                        y,
                        cw,
                        &trophies,
                        "Succès débloqués",
                        false,
                    );
                    y += 100;
                    y = gaming_lists(p, mx, mw, y, g, view.now);
                }
                None => {
                    y += empty_panel(p, mx, y, mw, "Activité de jeu non partagée.");
                }
            }
            y + 40
        }
    }
}
