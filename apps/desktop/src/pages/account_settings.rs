//! Signed-in "Mon compte" settings category.
//!
//! Built from the same pieces as the other settings categories: small
//! uppercase section headings above rounded cards, one row per setting with the
//! title and a short description on the left and the controls grouped on the
//! right (stacked under the text on narrow windows).

use super::account_ui::{ago_label, avatar_circle, initials};
use super::*;

const ROW_H: i32 = 76;
const CTL_H: i32 = 40;
const SMALL_H: i32 = 36;
const GAP_CTL: i32 = 8;
const MAX_FRIENDS_SHOWN: usize = 100;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Primary,
    Secondary,
    Danger,
}

/// One control on the right-hand side of a row.
enum Ctl {
    Text {
        text: String,
        ink: Color,
    },
    Switch(bool, Action),
    Segments {
        labels: Vec<String>,
        actions: Vec<Action>,
        active: usize,
    },
    Button {
        label: String,
        kind: Kind,
        action: Action,
        enabled: bool,
    },
    Input {
        value: String,
        placeholder: String,
        focused: bool,
        action: Action,
        width: i32,
    },
}

struct Row {
    title: String,
    desc: String,
    desc_ink: Color,
    /// Initials of a small round badge drawn before the text (friends).
    lead: Option<String>,
    ctls: Vec<Ctl>,
}

impl Row {
    fn new(title: impl Into<String>, desc: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            desc: desc.into(),
            desc_ink: MUT,
            lead: None,
            ctls: Vec::new(),
        }
    }
    fn ink(mut self, ink: Color) -> Self {
        self.desc_ink = ink;
        self
    }
    fn lead(mut self, initials: String) -> Self {
        self.lead = Some(initials);
        self
    }
    fn with(mut self, ctl: Ctl) -> Self {
        self.ctls.push(ctl);
        self
    }
}

fn button_ctl(label: &str, kind: Kind, action: Action, enabled: bool) -> Ctl {
    Ctl::Button {
        label: label.to_owned(),
        kind,
        action,
        enabled,
    }
}

fn input_ctl(value: &str, placeholder: &str, focused: bool, action: Action, width: i32) -> Ctl {
    Ctl::Input {
        value: value.to_owned(),
        placeholder: placeholder.to_owned(),
        focused,
        action,
        width,
    }
}

/// Civil date (UTC) of a Unix timestamp, `AAAA-MM-JJ`.
pub(super) fn iso_date(unix: i64) -> String {
    let z = unix.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

#[allow(clippy::too_many_arguments)] // Explicit geometry mirrors the shared painter helpers.
fn small_button(
    p: &mut Painter,
    x: i32,
    y: i32,
    w: i32,
    label: &str,
    kind: Kind,
    enabled: bool,
    action: Action,
) {
    let (bg, line, ink, hover) = match (kind, enabled) {
        (_, false) => (PANEL_HI, alpha(Color::WHITE, 14), FAINT, Hover::Soft),
        (Kind::Primary, true) => (VIO, alpha(VIO, 90), VIO_DARK, Hover::Glow),
        (Kind::Secondary, true) => (PANEL_HI, alpha(Color::WHITE, 28), TXT, Hover::Glow),
        (Kind::Danger, true) => (RED_DARK, alpha(RED, 110), RED, Hover::Danger),
    };
    if kind == Kind::Primary && enabled {
        p.gradient_rrect(
            x,
            y,
            w,
            SMALL_H,
            10,
            180.0,
            &[(0.0, VIO_HI), (1.0, VIO)],
            PANEL,
        );
    } else {
        p.rrect(x, y, w, SMALL_H, 10, bg);
    }
    p.rrect_line(x, y, w, SMALL_H, 10, line);
    p.text_center(x, w, y, SMALL_H, label, 12.5, W::Semi, ink);
    if enabled {
        p.hit_with(x, y, w, SMALL_H, 10, action, false, hover);
    }
}

#[allow(clippy::too_many_arguments)] // Explicit geometry mirrors the shared painter helpers.
fn input_box(
    p: &mut Painter,
    x: i32,
    y: i32,
    w: i32,
    value: &str,
    placeholder: &str,
    focused: bool,
    action: Action,
) {
    p.rrect(x, y, w, CTL_H, 12, PANEL_HI);
    p.rrect_line(x, y, w, CTL_H, 12, if focused { VIO } else { LINE });
    let (text, ink) = if value.is_empty() {
        (placeholder, FAINT)
    } else {
        (value, TXT)
    };
    p.text_fit(x + 14, y, CTL_H, text, 13.0, W::Reg, ink, w - 28);
    p.hit_with(x, y, w, CTL_H, 12, action, false, Hover::Soft);
}

fn segments(
    p: &mut Painter,
    x: i32,
    y: i32,
    w: i32,
    labels: &[String],
    actions: &[Action],
    active: usize,
) {
    let count = labels.len().max(1) as i32;
    p.rrect(x, y, w, CTL_H, 12, SIDE);
    p.rrect_line(x, y, w, CTL_H, 12, alpha(Color::WHITE, 22));
    let segment = (w - 8 - 4 * (count - 1)) / count;
    for (index, (label, action)) in labels.iter().zip(actions).enumerate() {
        let sx = x + 4 + index as i32 * (segment + 4);
        let on = index == active;
        if on {
            p.gradient_rrect(
                sx,
                y + 4,
                segment,
                32,
                9,
                180.0,
                &[(0.0, VIO_HI), (1.0, VIO)],
                SIDE,
            );
        }
        let shown = p.ellipsize(label, 12.5, W::Semi, segment - 12);
        p.text_center(
            sx,
            segment,
            y + 4,
            32,
            &shown,
            12.5,
            W::Semi,
            if on { VIO_DARK } else { MUT },
        );
        p.hit_with(sx, y + 4, segment, 32, 9, *action, false, Hover::Soft);
    }
}

/// Preferred width of a control; inputs may shrink, the rest never do.
fn control_width(p: &mut Painter, ctl: &Ctl) -> i32 {
    match ctl {
        Ctl::Text { text, .. } => p.width(text, 13.0, W::Semi).ceil() as i32,
        Ctl::Switch(..) => 44,
        Ctl::Segments { labels, .. } => 92 * labels.len() as i32 + 8,
        Ctl::Button { label, .. } => (p.width(label, 12.5, W::Semi).ceil() as i32 + 32).max(76),
        Ctl::Input { width, .. } => *width,
    }
}

/// Lays out and draws a card made of rows. Returns its height.
fn card(p: &mut Painter, x: i32, y: i32, w: i32, rows: Vec<Row>) -> i32 {
    card_with_header(p, x, y, w, 0, |_, _, _, _| {}, rows)
}

/// Same, with a custom header of `header_h` pixels drawn above the rows.
fn card_with_header(
    p: &mut Painter,
    x: i32,
    y: i32,
    w: i32,
    header_h: i32,
    header: impl FnOnce(&mut Painter, i32, i32, i32),
    rows: Vec<Row>,
) -> i32 {
    // Geometry first: the card background needs the total height.
    struct Placed {
        row: Row,
        h: i32,
        stacked: bool,
        widths: Vec<i32>,
    }
    let mut placed = Vec::with_capacity(rows.len());
    for row in rows {
        let lead_w = if row.lead.is_some() { 48 } else { 0 };
        let mut widths: Vec<i32> = row.ctls.iter().map(|c| control_width(p, c)).collect();
        let gaps = GAP_CTL * (widths.len() as i32 - 1).max(0);
        let total: i32 = widths.iter().sum::<i32>() + gaps;
        let min_text = 230 + lead_w;
        let stacked = w < 560 || (total > 0 && total > w - 40 - min_text);
        let text_w = if stacked {
            w - 40 - lead_w
        } else {
            w - 60 - total - lead_w
        };
        let desc_lines = if stacked {
            p.paragraph_height(text_w, 18, &row.desc, 12.0, W::Reg, 2) / 18
        } else {
            1
        };
        let h = if stacked {
            let text_h = 12 + 22 + 4 + desc_lines.max(1) * 18;
            if row.ctls.is_empty() {
                text_h + 14
            } else {
                text_h + 12 + CTL_H + 14
            }
        } else {
            ROW_H
        };
        if stacked {
            // Inputs give way so everything fits under the text.
            let avail = w - 40;
            let flexible: i32 = row
                .ctls
                .iter()
                .zip(&widths)
                .filter(|(c, _)| matches!(c, Ctl::Input { .. }))
                .map(|(_, w)| *w)
                .sum();
            let fixed = total - flexible;
            if total > avail && flexible > 0 {
                let room = (avail - fixed - gaps).max(110);
                let n_inputs = row
                    .ctls
                    .iter()
                    .filter(|c| matches!(c, Ctl::Input { .. }))
                    .count() as i32;
                for (ctl, width) in row.ctls.iter().zip(widths.iter_mut()) {
                    if matches!(ctl, Ctl::Input { .. }) {
                        *width = room / n_inputs.max(1);
                    }
                }
            }
        }
        placed.push(Placed {
            row,
            h,
            stacked,
            widths,
        });
    }
    let total_h: i32 = header_h + placed.iter().map(|r| r.h).sum::<i32>();
    panel(p, x, y, w, total_h, 16);
    if header_h > 0 {
        header(p, x, y, w);
        row_separator(p, x, y + header_h, w);
    }
    let mut ry = y + header_h;
    for (index, item) in placed.into_iter().enumerate() {
        if index > 0 {
            row_separator(p, x, ry, w);
        }
        let Placed {
            row,
            h,
            stacked,
            widths,
        } = item;
        let lead_w = if let Some(label) = &row.lead {
            let top = if stacked { ry + 12 } else { ry + (h - 36) / 2 };
            avatar_circle(p, x + 20 + 18, top + 18, 18, true, label, false, None);
            48
        } else {
            0
        };
        let total: i32 = widths.iter().sum::<i32>() + GAP_CTL * (widths.len() as i32 - 1).max(0);
        let tx = x + 20 + lead_w;
        if stacked {
            let text_w = w - 40 - lead_w;
            p.text_fit(tx, ry + 12, 22, &row.title, 14.0, W::Semi, TXT, text_w);
            p.paragraph(
                tx,
                ry + 38,
                text_w,
                18,
                &row.desc,
                12.0,
                W::Reg,
                row.desc_ink,
                2,
            );
        } else {
            let text_w = w - 60 - total - lead_w;
            p.text_fit(tx, ry + 17, 22, &row.title, 14.0, W::Semi, TXT, text_w);
            p.text_fit(
                tx,
                ry + 42,
                18,
                &row.desc,
                12.0,
                W::Reg,
                row.desc_ink,
                text_w,
            );
        }
        // Controls: right-aligned on one line, or left-aligned under the text.
        let (mut cx, cy) = if stacked {
            (x + 20, ry + h - 14 - CTL_H)
        } else {
            (x + w - 20 - total, ry + (ROW_H - CTL_H) / 2)
        };
        for (ctl, width) in row.ctls.into_iter().zip(widths) {
            match ctl {
                Ctl::Text { text, ink } => {
                    p.text(cx, cy, CTL_H, &text, 13.0, W::Semi, ink);
                }
                Ctl::Switch(on, action) => {
                    switch_control(p, cx, cy + (CTL_H - 24) / 2, on, action);
                }
                Ctl::Segments {
                    labels,
                    actions,
                    active,
                } => segments(p, cx, cy, width, &labels, &actions, active),
                Ctl::Button {
                    label,
                    kind,
                    action,
                    enabled,
                } => small_button(
                    p,
                    cx,
                    cy + (CTL_H - SMALL_H) / 2,
                    width,
                    &label,
                    kind,
                    enabled,
                    action,
                ),
                Ctl::Input {
                    value,
                    placeholder,
                    focused,
                    action,
                    ..
                } => input_box(p, cx, cy, width, &value, &placeholder, focused, action),
            }
            cx += width + GAP_CTL;
        }
        ry += h;
    }
    total_h
}

/// Banner and round avatar over the first card of the profile section.
fn profile_header(p: &mut Painter, x: i32, y: i32, w: i32, view: &AccountView<'_>) -> i32 {
    let pad = 12;
    let banner_h = if w >= 560 { 124 } else { 96 };
    let (bx, by, bw) = (x + pad, y + pad, w - 2 * pad);
    let top = p.accent_tint(90);
    p.gradient_rrect(
        bx,
        by,
        bw,
        banner_h,
        12,
        135.0,
        &[(0.0, top), (1.0, Color::rgb(0x1D, 0x19, 0x29))],
        PANEL,
    );
    if let Some(texture) = view.banner {
        // Rectangular banner image, only the outer corners follow the card.
        p.draw_profile_texture_rounded(texture, bx, by, bw, banner_h, 12);
        p.gradient_rrect(
            bx,
            by,
            bw,
            banner_h,
            12,
            90.0,
            &[
                (0.0, Color::rgba(10, 8, 16, 20)),
                (1.0, Color::rgba(10, 8, 16, 110)),
            ],
            Color::TRANSPARENT,
        );
    }
    p.rrect_line(bx, by, bw, banner_h, 12, alpha(Color::WHITE, 18));

    let r = 40;
    let (cx, cy) = (bx + 20 + r, by + banner_h);
    // Card-coloured ring so the avatar reads as sitting on top of the banner.
    p.circle(cx, cy, r + 4, PANEL);
    let name = view
        .social_profile
        .and_then(|profile| {
            profile
                .display_name
                .clone()
                .filter(|name| !name.trim().is_empty())
                .or_else(|| Some(profile.handle.clone()))
        })
        .unwrap_or_else(|| view.email.to_owned());
    if let Some(texture) = view.avatar {
        p.draw_profile_texture_circle(texture, cx - r, cy - r, r * 2);
        p.rrect_line(cx - r, cy - r, r * 2, r * 2, r, alpha(Color::WHITE, 40));
    } else {
        avatar_circle(p, cx, cy, r, true, &initials(&name), false, None);
    }
    let text_x = cx + r + 16;
    let text_w = (bx + bw - text_x).max(80);
    p.text_fit(
        text_x,
        by + banner_h + 8,
        26,
        &name,
        18.0,
        W::Semi,
        TXT,
        text_w,
    );
    let bio = view
        .social_profile
        .map(|profile| profile.bio.trim())
        .unwrap_or("");
    if bio.is_empty() {
        p.text_fit(
            text_x,
            by + banner_h + 34,
            20,
            "account.aucune_bio_pour_l_instant",
            12.5,
            W::Reg,
            FAINT,
            text_w,
        );
    } else {
        p.text_fit(
            text_x,
            by + banner_h + 34,
            20,
            bio,
            12.5,
            W::Reg,
            MUT,
            text_w,
        );
    }
    pad + banner_h + 62
}

/// Feedback strip (loading, error or success) shown right under the title.
fn feedback(p: &mut Painter, x: i32, y: i32, w: i32, view: &AccountView<'_>) -> i32 {
    let (text, ink, bg, icon) = if view.loading {
        (
            "ui.communication_avec_le_service_de_compte",
            VIO_HI,
            ACT,
            Icon::Refresh,
        )
    } else if let Some(error) = view.error {
        (error, RED, RED_DARK, Icon::Alert)
    } else if let Some(status) = view.status {
        (status, GREEN, GREEN_DARK, Icon::Check)
    } else {
        return 0;
    };
    let lines = p.paragraph_height(w - 64, 18, text, 12.5, W::Reg, 3);
    let h = (lines + 26).max(46);
    p.rrect(x, y, w, h, 14, bg);
    p.rrect_line(x, y, w, h, 14, alpha(ink, 70));
    p.icon(icon, x + 18, y + (h - 16) / 2, 16, ink, bg);
    p.paragraph(
        x + 46,
        y + (h - lines) / 2,
        w - 64,
        18,
        text,
        12.5,
        W::Reg,
        ink,
        3,
    );
    h + 18
}

fn visibility_index(value: &str) -> usize {
    match value {
        "public" => 0,
        "friends" => 1,
        _ => 2,
    }
}

/// Draws the whole signed-in category and returns its bottom edge.
pub(super) fn signed_in(p: &mut Painter, x: i32, y: i32, w: i32, view: &AccountView<'_>) -> i32 {
    let enabled = !view.loading;
    let mut cy = y;
    p.text_fit(x, cy, 28, "account.mon_compte", 21.0, W::Semi, TXT, w);
    cy += 44;
    cy += feedback(p, x, cy, w, view);

    // ---- connected accounts -----------------------------------------------------
    cy += settings_heading(p, x, cy, "account.section_connected");
    let rows: Vec<Row> = ["Steam", "Epic Games", "GOG"]
        .iter()
        .map(|name| {
            Row::new(*name, "account.connected_desc").with(Ctl::Text {
                text: "account.coming_soon".to_owned(),
                ink: FAINT,
            })
        })
        .collect();
    cy += card(p, x, cy, w, rows) + 22;

    // ---- account information ------------------------------------------------
    cy += settings_heading(p, x, cy, "account.section_informations");
    let rows = vec![
        Row::new("account.row_email", "account.row_email_desc").with(Ctl::Text {
            text: view.email.to_owned(),
            ink: SOFT,
        }),
    ];
    cy += card(p, x, cy, w, rows) + 22;

    // ---- security -------------------------------------------------------------
    cy += settings_heading(p, x, cy, "account.section_security");
    let rows = vec![
        Row::new("account.row_password", "account.row_password_desc").with(button_ctl(
            "account.change",
            Kind::Secondary,
            Action::AccountSendOwnResetLink,
            enabled,
        )),
    ];
    cy += card(p, x, cy, w, rows) + 22;

    // ---- family and parental controls -------------------------------------------
    cy += settings_heading(p, x, cy, "account.section_family");
    let guardian = view.family_members.iter().any(|member| {
        member.role == "guardian"
            && member.status == "active"
            && member.handle.as_deref() == Some(view.social_handle)
    });
    let mut family_rows = Vec::new();
    if view.family_members.is_empty() {
        family_rows.push(
            Row::new("account.family_create", "account.family_create_desc").with(button_ctl(
                "account.family_create_action",
                Kind::Primary,
                Action::AccountCreateFamily,
                enabled,
            )),
        );
    } else if guardian {
        family_rows.push(
            Row::new("account.invite_child", "account.invite_child_desc")
                .with(input_ctl(
                    view.friend_handle,
                    "ui.pseudonyme_amethys",
                    view.focused == Some(AccountField::FriendHandle),
                    Action::FocusFriendHandle,
                    170,
                ))
                .with(button_ctl(
                    "account.family_invite_action",
                    Kind::Primary,
                    Action::AccountInviteFamilyChild,
                    enabled && view.mfa_fresh,
                )),
        );
    }
    for (index, member) in view.family_members.iter().enumerate() {
        if member.role != "child" {
            continue;
        }
        let title = format!(
            "@{}",
            member.handle.as_deref().filter(|handle| !handle.is_empty()).unwrap_or("account")
        );
        let description = if member.status == "invited" {
            "account.family_invited".to_owned()
        } else if member.status == "active" {
            "account.family_active".to_owned()
        } else {
            member.status.clone()
        };
        let mut row = Row::new(title, description);
        if guardian && member.status == "active" {
            row = row.with(button_ctl(
                "account.family_remove",
                Kind::Danger,
                Action::AccountRemoveFamilyChild(index),
                enabled && view.mfa_fresh,
            ));
        } else if !guardian
            && member.status == "invited"
            && member.handle.as_deref() == Some(view.social_handle)
        {
            row = row
                .with(button_ctl(
                    "account.family_accept",
                    Kind::Primary,
                    Action::AccountAcceptFamilyInvitation(index),
                    enabled,
                ))
                .with(button_ctl(
                    "account.family_decline",
                    Kind::Secondary,
                    Action::AccountDeclineFamilyInvitation(index),
                    enabled,
                ));
        }
        family_rows.push(row);
        if guardian && member.status == "active" {
            let age = member.maximum_age_category.unwrap_or(12);
            family_rows.push(Row::new(
                "account.family_policy_age",
                "account.family_policy_age_desc",
            ).with(Ctl::Segments {
                labels: vec!["12".to_owned(), "15".to_owned(), "18".to_owned()],
                actions: vec![
                    Action::SetFamilyChildAgeCategory(index, 12),
                    Action::SetFamilyChildAgeCategory(index, 15),
                    Action::SetFamilyChildAgeCategory(index, 18),
                ],
                active: match age {
                    0..=12 => 0,
                    13..=15 => 1,
                    _ => 2,
                },
            }));
            for (field, title, description, value) in [
                (
                    FamilyPolicyField::ProfileDiscovery,
                    "account.family_policy_discovery",
                    "account.family_policy_discovery_desc",
                    member.allow_profile_discovery.unwrap_or(false),
                ),
                (
                    FamilyPolicyField::FriendRequests,
                    "account.family_policy_friend_requests",
                    "account.family_policy_friend_requests_desc",
                    member.allow_friend_requests.unwrap_or(false),
                ),
                (
                    FamilyPolicyField::Chat,
                    "account.family_policy_chat",
                    "account.family_policy_chat_desc",
                    member.allow_chat.unwrap_or(false),
                ),
                (
                    FamilyPolicyField::ExternalConnections,
                    "account.family_policy_external",
                    "account.family_policy_external_desc",
                    member.allow_external_connections.unwrap_or(false),
                ),
                (
                    FamilyPolicyField::MatureContent,
                    "account.family_policy_mature",
                    "account.family_policy_mature_desc",
                    member.allow_mature_content.unwrap_or(false),
                ),
                (
                    FamilyPolicyField::PurchaseApproval,
                    "account.family_policy_purchase",
                    "account.family_policy_purchase_desc",
                    member.require_purchase_approval.unwrap_or(true),
                ),
            ] {
                family_rows.push(Row::new(title, description).with(Ctl::Switch(
                    value,
                    Action::ToggleFamilyChildPolicy(index, field),
                )));
            }
        }
    }
    if family_rows.is_empty() {
        family_rows.push(Row::new("account.family_policy_summary", ""));
    }
    cy += card(p, x, cy, w, family_rows) + 22;

    // ---- personal data export --------------------------------------------------
    cy += settings_heading(p, x, cy, "account.section_data");
    let rows = vec![
        Row::new(
            "account.export_data",
            if view.mfa_fresh {
                "account.export_data_desc"
            } else {
                "account.reconnect_required"
            },
        )
        .with(button_ctl(
            "account.export_data_action",
            Kind::Secondary,
            Action::AccountExportData,
            enabled && view.mfa_fresh,
        )),
    ];
    cy += card(p, x, cy, w, rows) + 22;

    // ---- devices, sessions and passkeys -----------------------------------------
    cy += settings_heading(p, x, cy, "account.section_sessions");
    let mut rows = Vec::new();
    let kind = if cfg!(windows) {
        "Windows Hello"
    } else {
        "Passkey"
    };
    let mut used = vec![false; view.passkeys.len()];
    for (index, session) in view.sessions.iter().take(5).enumerate() {
        let device = session
            .device_name
            .as_deref()
            .filter(|name| !name.is_empty())
            .unwrap_or(if session.is_current {
                "ui.cet_appareil"
            } else {
                "ui.autre_appareil"
            })
            .to_owned();
        // Sessions created before the PC name was sent are all called
        // "Amethys Desktop": show this computer's real name for the current one.
        let device = if session.is_current && device == "Amethys Desktop" {
            crate::account_client::device_label()
        } else {
            device
        };
        // The passkey enrolled on this computer sits on the same line.
        let key = view.passkeys.iter().enumerate().position(|(i, k)| {
            let name = k.display_name.trim();
            !used[i]
                && (name.eq_ignore_ascii_case(device.trim())
                    || (session.is_current
                        && (name.is_empty()
                            || name == "Amethys Desktop"
                            || name == "Windows Hello")))
        });
        let base = if session.is_current {
            crate::locale::tf("ui.session_actuelle", &[])
        } else {
            let seen = ago_label(view.now, session.last_seen_at_unix);
            crate::locale::tf("account.last_seen", &[("n1", &seen)])
        };
        let desc = if key.is_some() {
            format!("{base} \u{b7} {kind}")
        } else {
            base
        };
        let mut row = Row::new(device, desc);
        if session.is_current {
            row = row.ink(GREEN);
        }
        if let Some(k) = key {
            used[k] = true;
            row = row.with(button_ctl(
                "account.remove_key",
                Kind::Danger,
                Action::AccountRevokePasskey(k),
                enabled && view.mfa_fresh,
            ));
        }
        if !session.is_current {
            row = row.with(button_ctl(
                "ui.revoquer",
                Kind::Danger,
                Action::AccountRevokeSession(index),
                enabled && view.mfa_fresh,
            ));
        }
        rows.push(row);
    }
    if view.sessions.is_empty() {
        rows.push(Row::new("ui.chargement_des_sessions_ou_aucune_session", ""));
    }
    if view.sessions.len() > 5 {
        rows.push(Row::new("ui.la_liste_est_limitee_aux_cinq", ""));
    }
    for (index, passkey) in view.passkeys.iter().enumerate() {
        if used[index] {
            continue;
        }
        let added = crate::locale::tf(
            "account.passkey_added",
            &[("n1", &iso_date(passkey.created_at_unix))],
        );
        let name = passkey.display_name.trim();
        let title = if name.is_empty() || name == "Amethys Desktop" {
            kind.to_owned()
        } else {
            format!("{kind} \u{b7} {name}")
        };
        rows.push(Row::new(title, added).with(button_ctl(
            "ui.revoquer",
            Kind::Danger,
            Action::AccountRevokePasskey(index),
            enabled && view.mfa_fresh,
        )));
    }
    rows.push(
        Row::new(
            "ui.ajouter_une_passkey",
            if !view.mfa_fresh {
                "account.reconnect_required"
            } else if cfg!(windows) {
                "account.add_passkey_desc_windows"
            } else {
                "account.add_passkey_desc"
            },
        )
        .with(button_ctl(
            "account.add",
            Kind::Primary,
            Action::AccountAddPasskey,
            enabled && view.mfa_fresh,
        )),
    );
    rows.push(
        Row::new(
            "ui.revoquer_toutes_les_autres_sessions",
            "account.revoke_others_desc",
        )
        .with(button_ctl(
            "ui.revoquer",
            Kind::Danger,
            Action::AccountRevokeOthers,
            enabled && view.mfa_fresh,
        )),
    );
    cy += card(p, x, cy, w, rows) + 28;

    // ---- sign out ---------------------------------------------------------------
    cy += settings_heading(p, x, cy, "account.section_logout");
    let danger_h = if w < 560 { 118 } else { ROW_H };
    p.rrect(x, cy, w, danger_h, 16, PANEL);
    p.rrect(x, cy, w, danger_h, 16, alpha(RED, 16));
    p.rrect_line(x, cy, w, danger_h, 16, alpha(RED, 70));
    if w < 560 {
        p.text_fit(
            x + 20,
            cy + 12,
            22,
            "account.se_deconnecter",
            14.0,
            W::Semi,
            TXT,
            w - 40,
        );
        p.paragraph(
            x + 20,
            cy + 38,
            w - 40,
            18,
            "account.logout_desc",
            12.0,
            W::Reg,
            MUT,
            2,
        );
        small_button(
            p,
            x + 20,
            cy + danger_h - 14 - SMALL_H,
            w - 40,
            "account.se_deconnecter",
            Kind::Danger,
            enabled,
            Action::AccountLogout,
        );
    } else {
        let bw = (p.width("account.se_deconnecter", 12.5, W::Semi).ceil() as i32 + 32).max(76);
        p.text_fit(
            x + 20,
            cy + 17,
            22,
            "account.se_deconnecter",
            14.0,
            W::Semi,
            TXT,
            w - 60 - bw,
        );
        p.text_fit(
            x + 20,
            cy + 42,
            18,
            "account.logout_desc",
            12.0,
            W::Reg,
            MUT,
            w - 60 - bw,
        );
        small_button(
            p,
            x + w - 20 - bw,
            cy + (danger_h - SMALL_H) / 2,
            bw,
            "account.se_deconnecter",
            Kind::Danger,
            enabled,
            Action::AccountLogout,
        );
    }
    cy += danger_h + 32;
    cy
}

/// The friends card (add a friend, pending requests, friend list). Shown on its
/// profile page. Returns its height.
pub(super) fn friends_card(
    p: &mut Painter,
    x: i32,
    y: i32,
    w: i32,
    view: &AccountView<'_>,
    max_friends: usize,
    show_add: bool,
) -> i32 {
    let enabled = !view.loading;
    let cy = y;
    let mut rows: Vec<Row> = Vec::new();
    if show_add {
        rows.push(
            Row::new("account.add_friend", "account.add_friend_desc")
                .with(input_ctl(
                    view.friend_handle,
                    "ui.pseudonyme_amethys",
                    view.focused == Some(AccountField::FriendHandle),
                    Action::FocusFriendHandle,
                    170,
                ))
                .with(button_ctl(
                    "account.send",
                    Kind::Primary,
                    Action::AccountRequestFriend,
                    enabled,
                ))
                .with(button_ctl(
                    "account.view_profile",
                    Kind::Secondary,
                    Action::ViewTypedProfile,
                    enabled,
                )),
        );
    }
    for (index, request) in view
        .friend_requests
        .iter()
        .filter(|request| !request.requested_by_me)
        .enumerate()
    {
        rows.push(
            Row::new(format!("@{}", request.handle), "account.request_received")
                .lead(initials(&request.handle))
                .with(button_ctl(
                    "account.accept",
                    Kind::Primary,
                    Action::AccountAcceptFriendRequest(index),
                    enabled,
                ))
                .with(button_ctl(
                    "account.decline",
                    Kind::Secondary,
                    Action::AccountDeclineFriendRequest(index),
                    enabled,
                )),
        );
    }
    for (index, request) in view
        .friend_requests
        .iter()
        .filter(|request| request.requested_by_me)
        .enumerate()
    {
        rows.push(
            Row::new(format!("@{}", request.handle), "account.request_pending")
                .lead(initials(&request.handle))
                .with(button_ctl(
                    "account.cancel",
                    Kind::Secondary,
                    Action::AccountCancelFriendRequest(index),
                    enabled,
                )),
        );
    }
    for (index, friend) in view
        .friends
        .iter()
        .enumerate()
        .take(max_friends.min(MAX_FRIENDS_SHOWN))
    {
        rows.push(
            Row::new(
                format!("@{}", friend.handle),
                crate::locale::tf(
                    "account.friend_since",
                    &[("n1", &iso_date(friend.since_unix))],
                ),
            )
            .lead(initials(&friend.handle))
            .with(button_ctl(
                "account.remove",
                Kind::Secondary,
                Action::AccountRemoveFriend(index),
                enabled,
            ))
            .with(button_ctl(
                "ui.bloquer",
                Kind::Danger,
                Action::AccountBlockFriend(index),
                enabled,
            )),
        );
    }
    card(p, x, cy, w, rows)
}

/// "Modifier le profil": everything public about the account, reached from the
/// profile page. Returns the bottom edge.
pub(super) fn profile_editor(
    p: &mut Painter,
    x: i32,
    y: i32,
    w: i32,
    view: &AccountView<'_>,
) -> i32 {
    let enabled = !view.loading;
    let mut cy = y;
    p.text_fit(
        x,
        cy,
        28,
        "account.modifier_le_profil",
        21.0,
        W::Semi,
        TXT,
        w,
    );
    cy += 44;
    cy += feedback(p, x, cy, w, view);
    // ---- profile ---------------------------------------------------------------
    let dirty = view.social_profile.is_some_and(|profile| {
        profile.handle != view.social_handle.trim()
            || profile.bio.trim() != view.social_bio.trim()
            || profile.profile_visibility != view.profile_visibility
            || profile.activity_visibility != view.activity_visibility
            || profile.show_presence != view.show_presence
            || profile.show_game_activity != view.show_game_activity
    });
    let has_avatar = view
        .social_profile
        .is_some_and(|profile| profile.avatar_asset_key.is_some());
    let has_banner = view
        .social_profile
        .is_some_and(|profile| profile.banner_asset_key.is_some());
    let vis_labels = || {
        vec![
            "account.vis_public".to_owned(),
            "account.vis_friends".to_owned(),
            "account.vis_private".to_owned(),
        ]
    };
    let image_row =
        |title: &str, desc: &str, present: bool, upload: Action, delete: Action| -> Row {
            let mut row = Row::new(title, desc).with(button_ctl(
                if present {
                    "account.replace"
                } else {
                    "account.import"
                },
                Kind::Secondary,
                upload,
                enabled,
            ));
            if present {
                row = row.with(button_ctl("account.delete", Kind::Danger, delete, enabled));
            }
            row
        };
    let mut rows = vec![
        Row::new("account.row_handle", "account.row_handle_desc").with(input_ctl(
            view.social_handle,
            "MonPseudo",
            view.focused == Some(AccountField::SocialHandle),
            Action::FocusSocialHandle,
            260,
        )),
        Row::new("account.row_bio", "account.row_bio_desc").with(input_ctl(
            view.social_bio,
            "ui.quelques_mots_sur_moi",
            view.focused == Some(AccountField::SocialBio),
            Action::FocusSocialBio,
            320,
        )),
        image_row(
            "account.row_avatar",
            "account.row_avatar_desc",
            has_avatar,
            Action::AccountUploadAvatar,
            Action::AccountDeleteAvatar,
        ),
        image_row(
            "account.row_banner",
            "account.row_banner_desc",
            has_banner,
            Action::AccountUploadBanner,
            Action::AccountDeleteBanner,
        ),
        Row::new(
            "account.row_profile_visibility",
            "account.row_profile_visibility_desc",
        )
        .with(Ctl::Segments {
            labels: vis_labels(),
            actions: (0..3).map(Action::SetSocialProfileVisibility).collect(),
            active: visibility_index(view.profile_visibility),
        }),
        Row::new(
            "account.row_activity_visibility",
            "account.row_activity_visibility_desc",
        )
        .with(Ctl::Segments {
            labels: vis_labels(),
            actions: (0..3).map(Action::SetSocialActivityVisibility).collect(),
            active: visibility_index(view.activity_visibility),
        }),
        Row::new("account.row_presence", "account.row_presence_desc").with(Ctl::Switch(
            view.show_presence,
            Action::ToggleSocialPresence,
        )),
        Row::new(
            "account.row_game_activity",
            "account.row_game_activity_desc",
        )
        .with(Ctl::Switch(
            view.show_game_activity,
            Action::ToggleSocialGameActivity,
        )),
    ];
    let save = Row::new(
        if dirty {
            "account.unsaved_changes"
        } else {
            "account.profile_up_to_date"
        },
        if dirty {
            "account.unsaved_changes_desc"
        } else {
            "account.profile_up_to_date_desc"
        },
    )
    .ink(if dirty { AMBER } else { MUT })
    .with(button_ctl(
        "ui.enregistrer_le_profil",
        Kind::Primary,
        Action::AccountSaveSocialProfile,
        enabled && dirty,
    ));
    rows.push(save);
    // The banner and avatar header is part of the same card as its rows.
    let header_h = profile_header_height(w);
    cy += card_with_header(
        p,
        x,
        cy,
        w,
        header_h,
        |p, hx, hy, hw| {
            profile_header(p, hx, hy, hw, view);
        },
        rows,
    ) + 22;

    cy + 32
}

fn profile_header_height(w: i32) -> i32 {
    12 + if w >= 560 { 124 } else { 96 } + 62
}

#[cfg(test)]
mod tests {
    use super::iso_date;
    use crate::gfx::{Fonts, Painter};
    use ghostengine::{Color, Texture};

    fn fonts() -> Fonts {
        Fonts::load(std::path::Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/fonts"
        )))
        .expect("fonts")
    }

    /// Opaque, bright-red image of the requested size.
    fn red_texture(w: u32, h: u32) -> Texture {
        Texture::new(w, h, vec![Color::rgb(255, 0, 0); (w * h) as usize]).unwrap()
    }

    #[test]
    fn avatar_is_a_true_anti_aliased_circle_for_any_image_shape() {
        let fonts = fonts();
        let background = Color::rgb(0x12, 0x10, 0x1A);
        for (tw, th) in [(256, 256), (1024, 300), (200, 900), (37, 41)] {
            let mut p = Painter::new(120, 120, &fonts);
            p.fill(0, 0, 120, 120, background);
            p.draw_profile_texture_circle(&red_texture(tw, th), 10, 10, 100);
            // Centre is the image, every corner of the square is untouched.
            assert_eq!(
                p.fb.get_pixel(60, 60),
                Some(Color::rgb(255, 0, 0)),
                "{tw}x{th}"
            );
            for (x, y) in [
                (10, 10),
                (109, 10),
                (10, 109),
                (109, 109),
                (12, 12),
                (107, 107),
            ] {
                assert_eq!(
                    p.fb.get_pixel(x, y),
                    Some(background),
                    "corner {x},{y} of {tw}x{th}"
                );
            }
            // The edge is anti-aliased: some pixels sit between image and background.
            let blended = (0..120)
                .flat_map(|y| (0..120).map(move |x| (x, y)))
                .filter_map(|(x, y)| p.fb.get_pixel(x, y))
                .filter(|c| *c != background && *c != Color::rgb(255, 0, 0))
                .count();
            assert!(blended > 100, "no anti-aliased edge for {tw}x{th}");
        }
    }

    #[test]
    fn banner_mask_keeps_a_rectangle_with_only_rounded_outer_corners() {
        let fonts = fonts();
        let background = Color::rgb(0x12, 0x10, 0x1A);
        let mut p = Painter::new(200, 80, &fonts);
        p.fill(0, 0, 200, 80, background);
        p.draw_profile_texture_rounded(&red_texture(1500, 360), 10, 10, 180, 60, 12);
        assert_eq!(p.fb.get_pixel(100, 40), Some(Color::rgb(255, 0, 0)));
        assert_eq!(p.fb.get_pixel(100, 11), Some(Color::rgb(255, 0, 0)));
        assert_eq!(p.fb.get_pixel(11, 40), Some(Color::rgb(255, 0, 0)));
        assert_eq!(p.fb.get_pixel(10, 10), Some(background));
    }

    #[test]
    fn unix_timestamps_become_iso_dates() {
        assert_eq!(iso_date(0), "1970-01-01");
        assert_eq!(iso_date(951_782_400), "2000-02-29");
        assert_eq!(iso_date(1_798_156_800), "2026-12-25");
        assert_eq!(iso_date(-86_400), "1969-12-31");
    }
}
