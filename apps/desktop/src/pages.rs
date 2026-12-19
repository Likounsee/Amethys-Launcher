//! The Amethys Launcher pages, drawn with GhostEngine primitives only.
//!
//! Every page adapts to the real window width through [`Layout`]. Production
//! data comes from Amethys Core, the local filesystem or the discovery service.
//! The explicit price-preview mode uses local fixtures and visibly labels them
//! as simulated; other unavailable features remain unavailable.

pub mod account_ui;
use crate::gfx::*;
use crate::status::{GameStatus, StatusKind};
use amethys_ipc::{
    IpcCatalogGameDetail, IpcCatalogSearchEntry, IpcCatalogStoreIdentity, IpcGameEntry,
};
use ghostengine::Color;

pub const SIDE_W: i32 = 240;
const GAP: i32 = 18;
const BTN_H: i32 = 40;
const MIN_CARD_W: i32 = 188;
const FOOTER_H: i32 = 58;
/// Portrait artwork uses a fixed 3:4 width-to-height ratio on every card.
fn cover_height(width: i32) -> i32 {
    width.max(1) * 4 / 3
}
/// How many installations discovered by a scan are listed at once.
const DETECTED_LIMIT: usize = 24;

// ------------------------------------------------------------------ layout
/// Geometry of the current window: sidebar on the left, one content column.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub w: i32,
    pub h: i32,
    /// Left edge of the content column.
    pub mx: i32,
    /// Width of the content column.
    pub mw: i32,
    pub side_w: i32,
    /// Logical-to-physical UI scale chosen from the actual window dimensions.
    pub scale: f32,
}

impl Layout {
    pub fn new(physical_w: i32, physical_h: i32) -> Self {
        // Use a 1280x800 logical design baseline. Larger displays scale every
        // primitive and font together; the cap prevents oversized controls on 4K.
        let scale = (((physical_w as f32 / 1280.0).min(physical_h as f32 / 800.0)) * 0.96)
            .clamp(0.96, 1.58);
        let w = (physical_w as f32 / scale).round() as i32;
        let h = (physical_h as f32 / scale).round() as i32;
        let side_w = if w < 900 || h < 520 { 72 } else { SIDE_W };
        let gutter = if w < 520 { 12 } else { 20 };
        let mx = side_w + gutter;
        let mw = (w - mx - gutter).max(160);
        Self {
            w,
            h,
            mx,
            mw,
            side_w,
            scale,
        }
    }

    /// Narrow windows stack toolbars and columns instead of placing them side by side.
    pub fn compact(&self) -> bool {
        self.mw < 760
    }

    /// Number of game-card columns for the current width.
    pub fn columns(&self) -> i32 {
        if self.mw < MIN_CARD_W * 2 + GAP {
            1
        } else {
            ((self.mw + GAP) / (MIN_CARD_W + GAP)).clamp(1, 8)
        }
    }

    pub fn card_width(&self) -> i32 {
        let cols = self.columns();
        (self.mw - GAP * (cols - 1)) / cols
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Active {
    Store,
    Library,
    Settings,
    /// Account profile (no sidebar entry highlighted).
    Account,
}

pub struct SidebarInfo {
    pub core_ok: bool,
    pub core_loading: bool,
    pub core_refreshing: bool,
    pub game_count: usize,
    pub account_signed_in: bool,
    pub account_initials: String,
    pub account_name: String,
    pub account_sub: String,
    pub account_menu_open: bool,
}

// ------------------------------------------------------------- small helpers
fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", crate::locale::t(if n > 1 { many } else { one }))
}

fn tone(kind: StatusKind) -> (Color, Color) {
    match kind {
        StatusKind::Ready => (GREEN, GREEN_DARK),
        StatusKind::NeedsExecutable | StatusKind::InvalidExecutable => (AMBER, AMBER_DARK),
        StatusKind::FolderMissing => (RED, RED_DARK),
    }
}

/// Keeps the end of `s` visible (used for text being typed).
fn tail_fit(p: &mut Painter, s: &str, size: f32, w: W, max_w: i32) -> String {
    if p.width(s, size, w) <= max_w as f32 {
        return s.to_owned();
    }
    let chars: Vec<char> = s.chars().collect();
    let mut start = 0;
    while start < chars.len() {
        let candidate = format!("…{}", chars[start..].iter().collect::<String>());
        if p.width(&candidate, size, w) <= max_w as f32 {
            return candidate;
        }
        start += 1;
    }
    "…".to_owned()
}

/// Soft violet light at the top of every page.
fn backdrop(p: &mut Painter, lay: &Layout) {
    let (x, w) = (lay.side_w, lay.w - lay.side_w);
    let accent_glow = p.accent_tint(40);
    let accent_gradient = p.accent_tint(42);
    p.gradient(
        x,
        0,
        w,
        640,
        180.0,
        &[(0.0, accent_gradient), (1.0, Color::rgba(11, 10, 17, 0))],
    );
    p.glow(x + w / 3, 0, 640, accent_glow, x, 0, w, 640);
    let accent_secondary_glow = p.accent_tint(18);
    p.glow(x + w - 120, 60, 420, accent_secondary_glow, x, 0, w, 480);
}

fn panel(p: &mut Painter, x: i32, y: i32, w: i32, h: i32, r: i32) {
    p.shadow(x, y, w, h, r, 10, 34);
    p.rrect(x, y, w, h, r, PANEL);
    p.rrect_line(x, y, w, h, r, alpha(Color::WHITE, 15));
}

// ---------------------------------------------------------------- components
#[derive(Clone, Copy, PartialEq)]
enum Btn {
    Primary,
    Secondary,
    Ghost,
    Danger,
}

fn button_width(p: &mut Painter, label: &str, icon: Option<Icon>) -> i32 {
    p.width(label, 13.5, W::Semi).round() as i32 + 36 + if icon.is_some() { 24 } else { 0 }
}

/// Draws a button and, when `action` is given, registers its hit region.
/// Returns the button width.
#[allow(clippy::too_many_arguments)]
fn button(
    p: &mut Painter,
    x: i32,
    y: i32,
    w: Option<i32>,
    label: &str,
    icon: Option<Icon>,
    kind: Btn,
    bg: Color,
    action: Option<Action>,
) -> i32 {
    let bw = w.unwrap_or_else(|| button_width(p, label, icon));
    let (ink, icon_bg, hover) = match kind {
        Btn::Primary => {
            p.gradient_rrect(x, y, bw, BTN_H, 12, 180.0, &[(0.0, VIO_HI), (1.0, VIO)], bg);
            (VIO_DARK, VIO, Hover::Glow)
        }
        Btn::Secondary => {
            p.rrect(x, y, bw, BTN_H, 12, PANEL_HI);
            p.rrect_line(x, y, bw, BTN_H, 12, alpha(Color::WHITE, 28));
            (TXT, PANEL_HI, Hover::Glow)
        }
        Btn::Ghost => {
            p.rrect_line(x, y, bw, BTN_H, 12, alpha(Color::WHITE, 30));
            (SOFT, bg, Hover::Soft)
        }
        Btn::Danger => {
            p.rrect(x, y, bw, BTN_H, 12, RED_DARK);
            p.rrect_line(x, y, bw, BTN_H, 12, alpha(RED, 110));
            (RED, RED_DARK, Hover::Danger)
        }
    };
    let tw = p.width(label, 13.5, W::Semi).round() as i32;
    let content = tw + if icon.is_some() { 24 } else { 0 };
    let mut cx = x + (bw - content) / 2;
    if let Some(ic) = icon {
        p.icon(ic, cx, y + (BTN_H - 16) / 2, 16, ink, icon_bg);
        cx += 24;
    }
    p.text(cx, y, BTN_H, label, 13.5, W::Semi, ink);
    if let Some(a) = action {
        p.hit_with(x, y, bw, BTN_H, 12, a, false, hover);
    }
    bw
}

/// A button that cannot be used right now (no hit region).
fn button_disabled(p: &mut Painter, x: i32, y: i32, label: &str, icon: Option<Icon>) -> i32 {
    let bw = button_width(p, label, icon);
    p.rrect(x, y, bw, BTN_H, 12, PANEL_HI);
    let tw = p.width(label, 13.5, W::Semi).round() as i32;
    let content = tw + if icon.is_some() { 24 } else { 0 };
    let mut cx = x + (bw - content) / 2;
    if let Some(ic) = icon {
        p.icon(ic, cx, y + (BTN_H - 16) / 2, 16, FAINT, PANEL_HI);
        cx += 24;
    }
    p.text(cx, y, BTN_H, label, 13.5, W::Semi, FAINT);
    bw
}

/// Filter pill with an optional count. Returns its width.
fn pill(
    p: &mut Painter,
    x: i32,
    y: i32,
    label: &str,
    count: Option<usize>,
    on: bool,
    action: Action,
) -> i32 {
    let wt = if on { W::Semi } else { W::Med };
    let tw = p.width(label, 13.0, wt).round() as i32;
    let count_text = count.map(|c| c.to_string());
    let cw = count_text
        .as_deref()
        .map_or(0, |t| p.width(t, 11.5, W::Semi).round() as i32 + 8);
    let w = 32 + tw + cw;
    if on {
        p.rrect(x, y, w, 34, 17, ACT);
        p.rrect_line(x, y, w, 34, 17, alpha(VIO, 150));
    } else {
        p.rrect(x, y, w, 34, 17, PANEL);
        p.rrect_line(x, y, w, 34, 17, alpha(Color::WHITE, 22));
    }
    p.text(
        x + 16,
        y,
        34,
        label,
        13.0,
        wt,
        if on { VIO_HI } else { SOFT },
    );
    if let Some(t) = count_text.as_deref() {
        p.text(
            x + 16 + tw + 8,
            y,
            34,
            t,
            11.5,
            W::Semi,
            if on { alpha(VIO_HI, 190) } else { FAINT },
        );
    }
    p.hit(x, y, w, 34, 17, action, false);
    w
}

/// Dark translucent label drawn on top of artwork.
fn chip(p: &mut Painter, x: i32, y: i32, label: &str, max_w: i32) {
    let text = p.ellipsize(label, 11.0, W::Semi, max_w - 18);
    let w = p.width(&text, 11.0, W::Semi).round() as i32 + 18;
    p.rrect(x, y, w, 22, 11, Color::rgba(8, 6, 14, 175));
    p.text(x + 9, y, 22, &text, 11.0, W::Semi, Color::WHITE);
}

/// Tinted status pill with a dot. Returns its width.
fn status_badge(p: &mut Painter, x: i32, y: i32, kind: StatusKind) -> i32 {
    let (fg, bg) = tone(kind);
    let label = kind.label();
    let w = p.width(label, 12.0, W::Semi).round() as i32 + 34;
    p.rrect(x, y, w, 26, 13, bg);
    p.rrect_line(x, y, w, 26, 13, alpha(fg, 70));
    p.circle(x + 14, y + 13, 3, fg);
    p.text(x + 24, y, 26, label, 12.0, W::Semi, fg);
    w
}

fn icon_badge(p: &mut Painter, x: i32, y: i32, size: i32, ic: Icon, fg: Color, bg: Color) {
    p.rrect(x, y, size, size, size / 3, bg);
    p.icon(ic, x + size / 4, y + size / 4, size / 2, fg, bg);
}

/// Big empty state with an optional call to action. Returns the height used.
#[allow(clippy::too_many_arguments)]
fn empty_state(
    p: &mut Painter,
    x: i32,
    y: i32,
    w: i32,
    ic: Icon,
    title: &str,
    description: &str,
    cta: Option<(&str, Action, Btn)>,
) -> i32 {
    let h = if cta.is_some() { 286 } else { 226 };
    panel(p, x, y, w, h, 20);
    p.glow(
        x + w / 2,
        y + 40,
        260,
        Color::rgba(122, 92, 232, 40),
        x + 1,
        y + 1,
        w - 2,
        h / 2,
    );
    p.round_corners(x, y, w, h, 20, BG);
    let cx = x + w / 2;
    p.gradient_rrect(
        cx - 30,
        y + 32,
        60,
        60,
        20,
        135.0,
        &[(0.0, ACT), (1.0, hex("#1B1432"))],
        PANEL,
    );
    p.rrect_line(cx - 30, y + 32, 60, 60, 20, alpha(VIO, 90));
    p.icon(ic, cx - 14, y + 48, 28, VIO_HI, ACT);
    p.text_center(x, w, y + 106, 30, title, 20.0, W::Disp, TXT);
    let dh = p.paragraph_height(w.min(560) - 40, 21, description, 13.5, W::Reg, 3);
    let lines = p.wrap(description, 13.5, W::Reg, w.min(560) - 40);
    for (i, line) in lines.iter().take(3).enumerate() {
        p.text_center(x, w, y + 142 + i as i32 * 21, 21, line, 13.5, W::Reg, MUT);
    }
    if let Some((label, action, kind)) = cta {
        let bw = button_width(p, label, None) + 16;
        button(
            p,
            cx - bw / 2,
            y + 142 + dh + 18,
            Some(bw),
            label,
            None,
            kind,
            PANEL,
            Some(action),
        );
    }
    h
}

// ------------------------------------------------------------------ sidebar
#[allow(clippy::too_many_arguments)]
fn nav_item(
    p: &mut Painter,
    y: i32,
    label: &str,
    ic: Icon,
    active: bool,
    badge: Option<(&str, bool)>,
    page: Page,
) {
    let (x, w, h) = (14, SIDE_W - 28, 44);
    if active {
        p.rrect(x, y, w, h, 12, ACT);
        p.rrect(x, y + 12, 3, 20, 2, VIO);
    }
    let bg = if active { ACT } else { SIDE };
    p.icon(
        ic,
        x + 16,
        y + 12,
        20,
        if active { VIO_HI } else { MUT },
        bg,
    );
    p.text(
        x + 48,
        y,
        h,
        label,
        14.0,
        if active { W::Semi } else { W::Med },
        if active { TXT } else { MUT },
    );
    if let Some((text, strong)) = badge {
        let tw = p.width(text, 11.0, W::Semi).round() as i32;
        let bw = tw + 16;
        let bx = x + w - 12 - bw;
        if strong {
            p.rrect(bx, y + 12, bw, 20, 10, alpha(Color::WHITE, 16));
            p.text(bx + 8, y + 12, 20, text, 11.0, W::Semi, SOFT);
        } else {
            p.rrect_line(bx, y + 12, bw, 20, 10, alpha(Color::WHITE, 36));
            p.text(bx + 8, y + 12, 20, text, 11.0, W::Semi, FAINT);
        }
    }
    p.hit_with(x, y, w, h, 12, Action::Go(page), true, Hover::Soft);
}

/// Returns non-overlapping compact navigation positions, leaving room for
/// the Core status dot below the final item.
fn compact_sidebar_nav_positions(height: i32) -> [i32; 3] {
    let item_height = 36;
    let top = 64;
    let bottom = (height - 16).max(top + item_height * 3 + 12);
    let gap = ((bottom - top - item_height * 3) / 2).clamp(6, 24);
    [top, top + item_height + gap, top + 2 * (item_height + gap)]
}

/// The account button: a full row in the wide sidebar, a round avatar in the rail.
fn sidebar_account(p: &mut Painter, lay: &Layout, info: &SidebarInfo) {
    let (vh, sw) = (lay.h, lay.side_w);
    let signed_in = info.account_signed_in;
    if sw < 100 {
        let positions = compact_sidebar_nav_positions(vh);
        if (vh - 16) - (positions[2] + 36) < 44 {
            return;
        }
        let (cx, cy) = (sw / 2, vh - 16 - 16);
        account_ui::avatar_circle(
            p,
            cx,
            cy,
            16,
            signed_in,
            &info.account_initials,
            info.account_menu_open,
        );
        p.hit_with(
            cx - 18,
            cy - 18,
            36,
            36,
            18,
            Action::ToggleAccountMenu,
            true,
            Hover::Glow,
        );
        return;
    }
    let (x, w, h) = (14, SIDE_W - 28, 52);
    let y = vh - 68 - 8 - h;
    if y < 212 {
        // Too short for a row: keep a small avatar next to the logo.
        let (cx, cy) = (sw - 14 - 16, 39);
        account_ui::avatar_circle(
            p,
            cx,
            cy,
            16,
            signed_in,
            &info.account_initials,
            info.account_menu_open,
        );
        p.hit_with(
            cx - 18,
            cy - 18,
            36,
            36,
            18,
            Action::ToggleAccountMenu,
            true,
            Hover::Glow,
        );
        return;
    }
    let open = info.account_menu_open;
    p.rrect(x, y, w, h, 14, if open { ACT } else { PANEL });
    p.rrect_line(x, y, w, h, 14, if open { alpha(VIO, 120) } else { LINE });
    account_ui::avatar_circle(
        p,
        x + 12 + 18,
        y + h / 2,
        18,
        signed_in,
        &info.account_initials,
        open,
    );
    let tx = x + 12 + 36 + 12;
    let tw = w - (tx - x) - 12;
    p.text_fit(tx, y + 8, 18, &info.account_name, 13.0, W::Semi, TXT, tw);
    p.text_fit(tx, y + 27, 16, &info.account_sub, 11.0, W::Reg, MUT, tw);
    p.hit_with(x, y, w, h, 14, Action::ToggleAccountMenu, true, Hover::Soft);
}

pub fn sidebar(p: &mut Painter, lay: &Layout, active: Active, info: &SidebarInfo) {
    let vh = lay.h;
    let sw = lay.side_w;
    p.fill(0, 0, sw, vh, SIDE);
    let sidebar_gradient = p.accent_tint(46);
    p.gradient(0, 0, sw, vh, 180.0, &[(0.0, sidebar_gradient), (1.0, SIDE)]);
    p.fill(sw - 1, 0, 1, vh, alpha(Color::WHITE, 14));
    let sidebar_glow = p.accent_tint(36);
    p.glow(0, 0, 260, sidebar_glow, 0, 0, sw - 1, 260);

    // Compact windows use a short icon rail. Its three controls keep a
    // fixed minimum gap even at the app's 200 px minimum window height.
    if sw < 100 {
        p.icon(Icon::Gem, (sw - 30) / 2, 22, 30, VIO, SIDE);
        let positions = compact_sidebar_nav_positions(vh);
        let entries = [
            (positions[0], Icon::Library, Active::Library, Page::Library),
            (positions[1], Icon::Bag, Active::Store, Page::Store),
            (positions[2], Icon::Gear, Active::Settings, Page::Settings),
        ];
        for (y, icon, item, page) in entries {
            let x = 8;
            let w = sw - 16;
            if active == item {
                p.rrect(x, y, w, 36, 11, ACT);
                p.rrect(x, y + 8, 3, 20, 2, VIO);
            }
            let bg = if active == item { ACT } else { SIDE };
            p.icon(
                icon,
                (sw - 18) / 2,
                y + 9,
                18,
                if active == item { VIO_HI } else { MUT },
                bg,
            );
            p.hit_with(x, y, w, 36, 11, Action::Go(page), true, Hover::Soft);
        }
        sidebar_account(p, lay, info);
        return;
    }

    p.icon(Icon::Gem, 24, 24, 30, VIO, SIDE);
    p.text(64, 24, 30, "Amethys", 21.0, W::Disp, TXT);
    p.text(28, 84, 16, "ui.navigation", 10.5, W::Semi, FAINT);
    let count = info.game_count.to_string();
    nav_item(
        p,
        106,
        "account.library",
        Icon::Library,
        active == Active::Library,
        Some((&count, true)),
        Page::Library,
    );
    nav_item(
        p,
        156,
        "ui.store",
        Icon::Bag,
        active == Active::Store,
        None,
        Page::Store,
    );
    sidebar_account(p, lay, info);
    nav_item(
        p,
        vh - 68,
        "ui.settings",
        Icon::Gear,
        active == Active::Settings,
        None,
        Page::Settings,
    );
}

// ---------------------------------------------------------------- toolbar bits
fn search_field(p: &mut Painter, x: i32, y: i32, w: i32, query: &str, focused: bool) {
    p.rrect(x, y, w, BTN_H, 12, PANEL_HI);
    if focused {
        p.rrect_line(x, y, w, BTN_H, 12, VIO);
        p.rrect_line(x + 1, y + 1, w - 2, BTN_H - 2, 11, alpha(VIO, 120));
    } else {
        p.rrect_line(x, y, w, BTN_H, 12, alpha(Color::WHITE, 24));
    }
    p.icon(
        Icon::Search,
        x + 14,
        y + 12,
        16,
        if focused { VIO_HI } else { MUT },
        PANEL_HI,
    );
    let reserve = if query.is_empty() { 0 } else { 34 };
    let max_w = w - 44 - 14 - reserve;
    if query.is_empty() {
        p.text(
            x + 42,
            y,
            BTN_H,
            "ui.search_for_a_game",
            13.5,
            W::Reg,
            FAINT,
        );
        if focused {
            p.rrect(x + 42, y + 11, 2, 18, 1, VIO_HI);
        }
    } else {
        let shown = tail_fit(p, query, 13.5, W::Reg, max_w);
        let tw = p.text(x + 42, y, BTN_H, &shown, 13.5, W::Reg, TXT).round() as i32;
        if focused {
            p.rrect(x + 43 + tw, y + 11, 2, 18, 1, VIO_HI);
        }
    }
    p.hit_with(
        x,
        y,
        w,
        BTN_H,
        12,
        Action::FocusLibrarySearch,
        false,
        Hover::Soft,
    );
    if !query.is_empty() {
        p.icon(Icon::Close, x + w - 30, y + 12, 16, MUT, PANEL_HI);
        p.hit_with(
            x + w - 36,
            y + 6,
            28,
            28,
            14,
            Action::ClearSearch,
            false,
            Hover::Glow,
        );
    }
}

fn sort_control(p: &mut Painter, right: i32, y: i32, active: usize) {
    let labels = ["ui.name", "ui.platform"];
    let widths: Vec<i32> = labels
        .iter()
        .map(|l| p.width(l, 12.5, W::Semi).round() as i32 + 26)
        .collect();
    let total: i32 = widths.iter().sum::<i32>() + 8;
    let x0 = right - total;
    let cap_w = p.width("ui.sort_by", 12.5, W::Reg).round() as i32;
    p.text(x0 - cap_w - 12, y, 34, "ui.sort_by", 12.5, W::Reg, FAINT);
    p.rrect(x0, y, total, 34, 17, PANEL);
    p.rrect_line(x0, y, total, 34, 17, alpha(Color::WHITE, 18));
    let mut sx = x0 + 4;
    for (i, label) in labels.iter().enumerate() {
        let sw = widths[i];
        if i == active {
            p.rrect(sx, y + 4, sw, 26, 13, ACT);
            p.rrect_line(sx, y + 4, sw, 26, 13, alpha(VIO, 90));
        }
        p.text(
            sx + 13,
            y + 4,
            26,
            label,
            12.5,
            W::Semi,
            if i == active { VIO_HI } else { MUT },
        );
        p.hit_with(
            sx,
            y + 4,
            sw,
            26,
            13,
            Action::SetLibrarySort(i),
            false,
            Hover::Soft,
        );
        sx += sw;
    }
}

fn sort_width(p: &mut Painter) -> i32 {
    let labels = ["ui.name", "ui.platform"];
    let inner: i32 = labels
        .iter()
        .map(|l| p.width(l, 12.5, W::Semi).round() as i32 + 26)
        .sum();
    inner + 8 + p.width("ui.sort_by", 12.5, W::Reg).round() as i32 + 12
}

// ------------------------------------------------------------- library data
/// Uses the shared Core IPC search semantics for local and catalogue metadata.
pub fn library_matches_query(game: &IpcGameEntry, query: &str) -> bool {
    amethys_ipc::game_matches_search_query(game, query)
}

/// Returns distinct, non-empty platform names in case-insensitive display order.
pub fn library_platforms(games: &[IpcGameEntry]) -> Vec<String> {
    // Discovery can return thousands of installations. A Vec scan for every
    // platform made building the filter list quadratic as the number of
    // distinct storefronts grew; a normalized set keeps deduplication linear.
    let mut seen = std::collections::HashSet::new();
    let mut platforms = games
        .iter()
        .map(|game| game.platform.trim())
        .filter(|platform| !platform.is_empty())
        .filter(|platform| seen.insert(platform.to_lowercase()))
        .map(str::to_owned)
        .collect::<Vec<_>>();
    platforms.sort_by_cached_key(|platform| platform.to_lowercase());
    platforms
}

pub struct LibraryView<'a> {
    pub games: &'a [IpcGameEntry],
    pub statuses: &'a [GameStatus],
    /// Per-game launch location selected by the user; absent entries use the primary path.
    pub selected_install_paths: &'a std::collections::HashMap<String, String>,
    pub detected: &'a [amethys_discovery::DetectedGame],
    pub scanning: bool,
    pub loading: bool,
    pub refreshing: bool,
    pub mutating: bool,
    pub progress: Option<&'a amethys_discovery::DiscoveryProgress>,
    /// `Some(n)` once a scan has finished: n installations were found.
    pub scan_found: Option<usize>,
    pub filter: usize,
    /// 0 = all, 1 = ready, 2 = needs setup, 3 = invalid executable, 4 = unavailable folder.
    pub status_filter: usize,
    pub sort: usize,
    pub query: &'a str,
    pub search_focused: bool,
    pub core_error: Option<&'a str>,
    /// Maximum number of cards drawn before "Afficher plus".
    pub limit: usize,
}

/// Indices of the games to show, filtered then sorted. Pure and testable.
fn visible_games_with_statuses(view: &LibraryView, statuses: &[GameStatus]) -> Vec<usize> {
    let platforms = library_platforms(view.games);
    let active = if view.filter <= platforms.len() {
        view.filter
    } else {
        0
    };
    let selected = active
        .checked_sub(1)
        .and_then(|i| platforms.get(i))
        .map(String::as_str);
    let mut visible: Vec<usize> = (0..view.games.len())
        .filter(|&i| {
            selected.is_none_or(|pl| view.games[i].platform.trim().eq_ignore_ascii_case(pl))
        })
        .filter(|&i| library_matches_query(&view.games[i], view.query))
        .filter(|&i| library_status_filter_matches(statuses.get(i), view.status_filter))
        .collect();
    // Cache each normalized key once. A comparator that lowercases both
    // names/platforms on every comparison does O(n log n) allocations on a
    // large library and makes sorting noticeably more expensive.
    visible.sort_by_cached_key(|&index| {
        let game = &view.games[index];
        let name = game.name.to_lowercase();
        let platform = game.platform.to_lowercase();
        let stable_id = game.id.clone();
        match view.sort % 2 {
            0 => (name, String::new(), String::new(), stable_id),
            _ => (platform, name, String::new(), stable_id),
        }
    });
    visible
}

fn library_status_filter_matches(status: Option<&GameStatus>, filter: usize) -> bool {
    match filter {
        0 => true,
        1 => status.is_some_and(|status| status.kind == StatusKind::Ready),
        2 => status.is_some_and(|status| status.kind == StatusKind::NeedsExecutable),
        3 => status.is_some_and(|status| status.kind == StatusKind::InvalidExecutable),
        4 => status.is_some_and(|status| status.kind == StatusKind::FolderMissing),
        // Invalid persisted or IPC filter values must never broaden the library
        // view unexpectedly; valid values are the explicit 0..=4 cases above.
        _ => false,
    }
}

pub fn visible_games(view: &LibraryView) -> Vec<usize> {
    visible_games_with_statuses(view, view.statuses)
}

// -------------------------------------------------------------- game card
#[allow(clippy::too_many_arguments)] // Page layout helpers receive explicit geometry and content.
fn game_card(
    p: &mut Painter,
    x: i32,
    y: i32,
    cw: i32,
    ch: i32,
    index: usize,
    game: &IpcGameEntry,
    install_path: &str,
    status: Option<&GameStatus>,
) {
    let total_h = ch + FOOTER_H;
    let kind = status.map_or(StatusKind::NeedsExecutable, |s| s.kind);
    p.shadow(x, y, cw, total_h, 14, 9, 40);
    p.fill(x, y, cw, total_h, PANEL);
    let artwork_id = game.catalogue_game_id.as_deref().unwrap_or(&game.id);
    let has_cover = p.cover_or_placeholder(artwork_id, &game.id, &game.name, x, y, cw, ch);
    let lh = 20;
    let lines = p.paragraph_height(cw - 28, lh, &game.name, 16.0, W::Disp, 2);
    let title_y = y + ch - 14 - lines;
    // Anchor the fade to the actual title block instead of a fixed percentage
    // of the cover. This guarantees the artwork is already dark exactly where
    // the title begins, and remains dark through the final pixel above footer.
    let title_fade_fraction = (ch - (title_y - y)) as f32 / ch.max(1) as f32;
    // Keep the title as the visual anchor, but give the fade enough vertical
    // room to remain perceptible across the artwork instead of concentrating
    // the whole transition in a narrow strip immediately behind the title.
    let fade_fraction = title_fade_fraction.max(0.55).clamp(0.01, 1.0);
    p.scrim(x, y, cw, ch, fade_fraction, 255);
    // Cover the final physical rows all the way to the exact footer boundary.
    // The painter computes this from absolute coordinates, avoiding a 1 px
    // gap when y and ch round in opposite directions at high-DPI scales.
    p.fill_to_bottom_edge(x, y, cw, y + ch, 2, Color::rgba(8, 6, 14, 255));
    if !has_cover {
        // Make it clear that this is an original temporary placeholder, not
        // a provider-supplied game image.
        chip(p, x + 10, y + 38, "ui.visuel_temporaire", cw - 20);
    }

    chip(p, x + 10, y + 10, &game.platform, cw - 60);
    if kind != StatusKind::Ready {
        let (fg, _) = tone(kind);
        p.circle(x + cw - 21, y + 21, 11, Color::rgba(8, 6, 14, 200));
        p.icon(
            Icon::Alert,
            x + cw - 27,
            y + 15,
            12,
            fg,
            Color::rgba(8, 6, 14, 255),
        );
    }
    p.paragraph(
        x + 14,
        title_y,
        cw - 28,
        lh,
        &game.name,
        16.0,
        W::Disp,
        Color::WHITE,
        2,
    );

    let (fg, _) = tone(kind);
    let fy = y + ch;
    p.circle(x + 18, fy + 22, 4, fg);
    p.text(x + 29, fy + 12, 20, kind.label(), 12.5, W::Semi, fg);
    let path = p.ellipsize_path(install_path, 11.0, W::Reg, cw - 32 - 44);
    p.text(x + 16, fy + 35, 16, &path, 11.0, W::Reg, FAINT);

    p.round_corners(x, y, cw, total_h, 14, BG);
    p.rrect_line(x, y, cw, total_h, 14, alpha(Color::WHITE, 20));
    p.hit_with(
        x,
        y,
        cw,
        total_h,
        14,
        Action::SelectGame(index),
        false,
        Hover::Card,
    );
    if kind == StatusKind::Ready {
        let (bx, by) = (x + cw - 14 - 32, fy + 10);
        p.circle(bx + 16, by + 16, 16, VIO);
        p.icon(Icon::Play, bx + 9, by + 9, 14, VIO_DARK, VIO);
        p.hit_with(
            bx - 2,
            by - 2,
            36,
            36,
            18,
            Action::LaunchGame(index),
            false,
            Hover::Glow,
        );
    }
}

// ----------------------------------------------------------------- library
pub fn library(p: &mut Painter, lay: &Layout, view: &LibraryView) -> i32 {
    backdrop(p, lay);
    let (mx, mw) = (lay.mx, lay.mw);
    let compact = lay.compact();
    let games = view.games;
    // The App refreshes these filesystem-backed statuses when library data or
    // the selected installation changes. Rendering must remain filesystem-free.
    let visible = visible_games_with_statuses(view, view.statuses);
    let selected_statuses = view.statuses;

    // ---- header
    p.text(mx, 28, 42, "account.library", 34.0, W::Disp, TXT);
    // ---- toolbar: search, refresh, detect
    let refresh_w = button_width(p, "ui.refresh", Some(Icon::Refresh));
    let scan_label = if view.scanning {
        "ui.cancel"
    } else {
        "ui.detect_games"
    };
    let scan_icon = if view.scanning {
        Icon::Close
    } else {
        Icon::Search
    };
    let scan_w = button_width(p, scan_label, Some(scan_icon));
    let search_w = if compact { mw } else { 300 };
    let toolbar_w = search_w + 12 + refresh_w + 12 + scan_w;
    let (tx, ty) = if compact {
        (mx, 108)
    } else {
        (mx + mw - toolbar_w, 30)
    };
    search_field(p, tx, ty, search_w, view.query, view.search_focused);
    // On narrow windows, put the actions on a second row rather than forcing
    // the search field and buttons outside the content column.
    let stack_actions = compact && mw < refresh_w + scan_w + 12;
    let actions_x = if stack_actions {
        mx
    } else if compact {
        mx + mw - refresh_w - 12 - scan_w
    } else {
        tx + search_w + 12
    };
    let actions_y = if compact { ty + BTN_H + 12 } else { ty };
    let scan_x = if stack_actions {
        mx
    } else {
        actions_x + refresh_w + 12
    };
    let scan_y = actions_y + if stack_actions { BTN_H + 8 } else { 0 };
    if view.loading || view.mutating {
        button_disabled(
            p,
            actions_x,
            actions_y,
            if view.mutating {
                "ui.working"
            } else {
                "ui.refresh"
            },
            Some(Icon::Refresh),
        );
    } else {
        button(
            p,
            actions_x,
            actions_y,
            Some(refresh_w),
            "ui.refresh",
            Some(Icon::Refresh),
            Btn::Secondary,
            BG,
            Some(Action::RefreshLibrary),
        );
    }
    if view.scanning {
        button(
            p,
            scan_x,
            scan_y,
            Some(scan_w),
            scan_label,
            Some(scan_icon),
            Btn::Secondary,
            BG,
            Some(Action::CancelScan),
        );
    } else if view.loading || view.mutating {
        button_disabled(
            p,
            scan_x,
            scan_y,
            if view.mutating {
                "ui.operation_in_progress"
            } else {
                scan_label
            },
            Some(scan_icon),
        );
    } else {
        button(
            p,
            scan_x,
            scan_y,
            Some(scan_w),
            scan_label,
            Some(scan_icon),
            Btn::Primary,
            BG,
            Some(Action::ScanGames),
        );
    }
    let mut y = if compact { scan_y + BTN_H + 22 } else { 118 };

    // ---- scan progress
    if view.scanning {
        panel(p, mx, y, mw, 78, 16);
        p.text(
            mx + 22,
            y + 14,
            22,
            "ui.scanning_for_installed_games",
            14.0,
            W::Semi,
            TXT,
        );
        let (label, ratio) = match view.progress {
            Some(pr) => (
                crate::locale::tf(
                    "ui.sources_trouve_s",
                    &[
                        ("n1", &(pr.source).to_string()),
                        ("n2", &(pr.completed).to_string()),
                        ("n3", &(pr.total).to_string()),
                        ("n4", &(pr.found).to_string()),
                    ],
                ),
                if pr.total > 0 {
                    pr.completed as f32 / pr.total as f32
                } else {
                    0.0
                },
            ),
            None => ("ui.preparing_scan".to_owned(), 0.0),
        };
        let label = p.ellipsize(&label, 12.0, W::Reg, mw - 44);
        p.text(mx + 22, y + 36, 18, &label, 12.0, W::Reg, MUT);
        let bar_w = mw - 44;
        p.rrect(mx + 22, y + 60, bar_w, 6, 3, alpha(Color::WHITE, 18));
        let fill = ((bar_w as f32 * ratio.clamp(0.0, 1.0)) as i32)
            .max(if view.progress.is_some() { 10 } else { 0 });
        if fill > 0 {
            p.gradient_rrect(
                mx + 22,
                y + 60,
                fill,
                6,
                3,
                90.0,
                &[(0.0, VIO_LO), (1.0, VIO_HI)],
                PANEL,
            );
        }
        y += 78 + GAP;
    }

    // ---- Core error
    if let Some(error) = view.core_error {
        let narrow_error = mw < 420;
        let msg_w = if narrow_error { mw - 40 } else { mw - 200 };
        let msg_h = p.paragraph_height(msg_w, 19, error, 12.5, W::Reg, 3);
        let h = if narrow_error {
            (msg_h + 148).max(180)
        } else {
            (msg_h + 62).max(92)
        };
        panel(p, mx, y, mw, h, 16);
        icon_badge(p, mx + 20, y + 20, 44, Icon::Alert, AMBER, AMBER_DARK);
        if narrow_error {
            p.text(
                mx + 76,
                y + 16,
                24,
                "ui.core_unavailable",
                15.0,
                W::Semi,
                TXT,
            );
            p.paragraph(mx + 20, y + 72, msg_w, 19, error, 12.5, W::Reg, MUT, 3);
            if view.loading {
                button_disabled(
                    p,
                    mx + 20,
                    y + h - 20 - BTN_H,
                    "ui.retry",
                    Some(Icon::Refresh),
                );
            } else {
                button(
                    p,
                    mx + 20,
                    y + h - 20 - BTN_H,
                    Some(120),
                    "ui.retry",
                    Some(Icon::Refresh),
                    Btn::Secondary,
                    PANEL,
                    Some(Action::RefreshLibrary),
                );
            }
        } else {
            p.text(
                mx + 80,
                y + 16,
                24,
                "ui.unable_to_connect_to_amethys",
                16.0,
                W::Semi,
                TXT,
            );
            p.paragraph(mx + 80, y + 44, mw - 240, 19, error, 12.5, W::Reg, MUT, 3);
            if view.loading {
                button_disabled(
                    p,
                    mx + mw - 20 - 120,
                    y + (h - BTN_H) / 2,
                    "ui.retry",
                    Some(Icon::Refresh),
                );
            } else {
                button(
                    p,
                    mx + mw - 20 - 120,
                    y + (h - BTN_H) / 2,
                    Some(120),
                    "ui.retry",
                    Some(Icon::Refresh),
                    Btn::Secondary,
                    PANEL,
                    Some(Action::RefreshLibrary),
                );
            }
        }
        y += h + GAP;
    }

    // ---- initial loading state
    if view.loading && games.is_empty() && view.core_error.is_none() {
        panel(p, mx, y, mw, 132, 18);
        icon_badge(p, mx + 22, y + 24, 44, Icon::Refresh, VIO_HI, ACT);
        p.text_fit(
            mx + 82,
            y + 22,
            24,
            "ui.loading_library",
            16.0,
            W::Semi,
            TXT,
            mw - 106,
        );
        p.paragraph(
            mx + 82,
            y + 52,
            mw - 106,
            42,
            "ui.connecting_to_amethys_core",
            12.5,
            W::Reg,
            MUT,
            2,
        );
        p.rrect(mx + 82, y + 104, mw - 104, 5, 3, alpha(Color::WHITE, 18));
        p.gradient_rrect(
            mx + 82,
            y + 104,
            (mw - 104) / 3,
            5,
            3,
            90.0,
            &[(0.0, VIO_LO), (1.0, VIO_HI)],
            PANEL,
        );
        y += 132 + GAP;
    }

    // ---- filters and sort
    if !games.is_empty() {
        let platforms = library_platforms(games);
        let active = if view.filter <= platforms.len() {
            view.filter
        } else {
            0
        };
        let sort_w = sort_width(p);
        let avail = if compact { mw } else { mw - sort_w - 24 };
        let (mut fx, mut fy) = (mx, y);
        let w_all = pill(
            p,
            fx,
            fy,
            "ui.all",
            Some(games.len()),
            active == 0,
            Action::LibFilter(0),
        );
        fx += w_all + 8;
        for (i, platform) in platforms.iter().enumerate() {
            let n = games
                .iter()
                .filter(|g| g.platform.trim().eq_ignore_ascii_case(platform))
                .count();
            let est = p.width(platform, 13.0, W::Semi).round() as i32
                + 32
                + p.width(&n.to_string(), 11.5, W::Semi).round() as i32
                + 8;
            if fx + est > mx + avail && fx > mx {
                fx = mx;
                fy += 42;
            }
            fx += pill(
                p,
                fx,
                fy,
                platform,
                Some(n),
                active == i + 1,
                Action::LibFilter(i + 1),
            ) + 8;
        }
        if compact {
            fy += 46;
        }
        sort_control(p, mx + mw, if compact { fy } else { y }, view.sort % 2);
        y = fy + 34 + if compact { 0 } else { 22 };
        if compact {
            y += 8;
        }
    }

    // ---- grid or empty states
    // Visibility and status ordering use the same selected-install snapshot.
    if games.is_empty() && view.core_error.is_none() && !view.loading {
        let cta = if view.scanning {
            None
        } else {
            Some(("ui.detect_games", Action::ScanGames, Btn::Primary))
        };
        y += empty_state(
            p,
            mx,
            y,
            mw,
            Icon::Gem,
            "ui.library_empty",
            "ui.run_detection_to_import_your",
            cta,
        ) + GAP;
    } else if !games.is_empty() && visible.is_empty() {
        let filters_active =
            !view.query.trim().is_empty() || view.status_filter != 0 || view.filter != 0;
        let (title, desc, cta) = if filters_active {
            (
                "ui.no_results",
                "ui.no_games_match_these_filters",
                ("ui.reset_filters", Action::ClearLibraryFilters),
            )
        } else {
            (
                "ui.no_games_for_this_filter",
                "ui.no_saved_games_match_this",
                ("ui.show_all_games", Action::LibFilter(0)),
            )
        };
        y += empty_state(
            p,
            mx,
            y,
            mw,
            Icon::Search,
            title,
            desc,
            Some((cta.0, cta.1, Btn::Secondary)),
        ) + GAP;
    } else if !visible.is_empty() {
        if visible.len() != games.len() {
            p.text(
                mx,
                y - 8,
                22,
                &crate::locale::tf(
                    "ui.sur_affiches",
                    &[
                        ("n1", &(visible.len()).to_string()),
                        (
                            "n2",
                            &(plural(games.len(), "ui.games_word_one", "ui.games_word_other"))
                                .to_string(),
                        ),
                    ],
                ),
                12.5,
                W::Reg,
                MUT,
            );
            y += 22;
        }
        let cols = lay.columns();
        let cw = lay.card_width();
        let ch = cover_height(cw);
        let row_h = ch + FOOTER_H + GAP;
        let shown = visible.len().min(view.limit.max(1));
        for (n, &index) in visible.iter().take(shown).enumerate() {
            let (col, row) = (n as i32 % cols, n as i32 / cols);
            let game = &games[index];
            let install_path = view
                .selected_install_paths
                .get(&game.id)
                .map(String::as_str)
                .unwrap_or(&game.install_path);
            game_card(
                p,
                mx + col * (cw + GAP),
                y + row * row_h,
                cw,
                ch,
                index,
                game,
                install_path,
                selected_statuses.get(index),
            );
        }
        let rows = (shown as i32 + cols - 1) / cols;
        y += rows * row_h + 6;
        if visible.len() > shown {
            let more = (visible.len() - shown).min(48);
            let label = crate::locale::tf(
                "ui.show_more_2",
                &[(
                    "count",
                    &plural(more, "ui.games_word_one", "ui.games_word_other"),
                )],
            );
            let bw = button_width(p, &label, None) + 24;
            button(
                p,
                mx + (mw - bw) / 2,
                y,
                Some(bw),
                &label,
                None,
                Btn::Secondary,
                BG,
                Some(Action::ShowMoreGames),
            );
            p.text_center(
                mx,
                mw,
                y + BTN_H + 8,
                18,
                &crate::locale::tf(
                    "ui.affiches_sur",
                    &[
                        ("shown", &(shown).to_string()),
                        ("n1", &(visible.len()).to_string()),
                    ],
                ),
                12.0,
                W::Reg,
                FAINT,
            );
            y += BTN_H + 40;
        }
    }

    // ---- detected installations
    if !view.detected.is_empty() {
        y += 14;
        p.text(mx, y, 30, "ui.detected_installations", 22.0, W::Disp, TXT);
        p.text_right(
            mx + mw,
            y,
            30,
            &crate::locale::tf(
                "ui.a_importer",
                &[("n1", &(view.detected.len()).to_string())],
            ),
            13.0,
            W::Reg,
            MUT,
        );
        y += 42;
        let bulk_label = crate::locale::tf(
            "ui.import_all_2",
            &[("count", &view.detected.len().to_string())],
        );
        let bulk_width = button_width(p, &bulk_label, Some(Icon::Check));
        if view.mutating {
            button_disabled(p, mx, y, &bulk_label, Some(Icon::Check));
        } else {
            button(
                p,
                mx,
                y,
                Some(bulk_width),
                &bulk_label,
                Some(Icon::Check),
                Btn::Primary,
                BG,
                Some(Action::ImportAllDetectedGames),
            );
        }
        y += BTN_H + 12;
        for (index, game) in view.detected.iter().take(DETECTED_LIMIT).enumerate() {
            if mw < 420 {
                panel(p, mx, y, mw, 96, 14);
                let pw = p.width(game.platform, 11.5, W::Semi).round() as i32 + 20;
                p.rrect(mx + 18, y + 10, pw, 22, 11, ACT);
                p.text(mx + 28, y + 10, 22, game.platform, 11.5, W::Semi, VIO_HI);
                if view.mutating {
                    button_disabled(p, mx + mw - 18 - 92, y + 8, "ui.in_progress", None);
                } else {
                    button(
                        p,
                        mx + mw - 18 - 92,
                        y + 8,
                        Some(92),
                        "ui.import",
                        None,
                        Btn::Primary,
                        PANEL,
                        Some(Action::ImportDetectedGame(index)),
                    );
                }
                p.text_fit(mx + 18, y + 38, 22, &game.name, 13.0, W::Semi, TXT, mw - 36);
                let path =
                    p.ellipsize_path(&game.install_path.to_string_lossy(), 10.5, W::Reg, mw - 36);
                p.text(mx + 18, y + 64, 16, &path, 10.5, W::Reg, FAINT);
                y += 96 + 10;
            } else {
                panel(p, mx, y, mw, 66, 14);
                let pw = p.width(game.platform, 11.5, W::Semi).round() as i32 + 20;
                p.rrect(mx + 18, y + 22, pw, 22, 11, ACT);
                p.text(mx + 28, y + 22, 22, game.platform, 11.5, W::Semi, VIO_HI);
                let text_x = mx + 18 + pw + 16;
                let max_w = mw - (text_x - mx) - 150;
                p.text_fit(text_x, y + 10, 24, &game.name, 14.5, W::Semi, TXT, max_w);
                let path =
                    p.ellipsize_path(&game.install_path.to_string_lossy(), 11.5, W::Reg, max_w);
                p.text(text_x, y + 34, 18, &path, 11.5, W::Reg, FAINT);
                if view.mutating {
                    button_disabled(p, mx + mw - 18 - 112, y + 13, "ui.in_progress", None);
                } else {
                    button(
                        p,
                        mx + mw - 18 - 112,
                        y + 13,
                        Some(112),
                        "ui.import",
                        None,
                        Btn::Primary,
                        PANEL,
                        Some(Action::ImportDetectedGame(index)),
                    );
                }
                y += 66 + 10;
            }
        }
        if view.detected.len() > DETECTED_LIMIT {
            p.text(
                mx,
                y + 2,
                20,
                &crate::locale::tf(
                    "ui.premieres_installations_affichees_sur_importez_les",
                    &[
                        ("DETECTED_LIMIT", &(DETECTED_LIMIT).to_string()),
                        ("n1", &(view.detected.len()).to_string()),
                    ],
                ),
                12.0,
                W::Reg,
                MUT,
            );
            y += 28;
        }
    } else if view.scan_found == Some(0) {
        y += 8;
        panel(p, mx, y, mw, 72, 16);
        icon_badge(p, mx + 18, y + 16, 40, Icon::Check, GREEN, GREEN_DARK);
        p.text(
            mx + 72,
            y,
            72,
            "ui.no_new_installations_to_import",
            14.0,
            W::Med,
            TXT,
        );
        y += 72 + GAP;
    }
    // Keep only a small breathing gap after the final library section.
    // A large fixed tail made the scroll area feel longer than its content.
    y + 12
}

// ------------------------------------------------------------- game detail
pub struct DetailView<'a> {
    pub game: Option<&'a IpcGameEntry>,
    pub index: usize,
    pub status: Option<GameStatus>,
    pub executable_draft: &'a str,
    pub editing_executable: bool,
    pub selected_install_path: Option<&'a str>,
}

/// One label / value row of an information panel. Returns the row height.
#[allow(clippy::too_many_arguments)] // Page layout helpers receive explicit geometry and content.
fn info_row(
    p: &mut Painter,
    x: i32,
    y: i32,
    w: i32,
    first: bool,
    label: &str,
    value: &str,
    color: Color,
    ic: Option<Icon>,
) -> i32 {
    if !first {
        p.fill(x, y, w, 1, alpha(Color::WHITE, 12));
    }
    if w < 280 {
        p.text_fit(x, y + 5, 18, label, 11.5, W::Reg, MUT, w);
        let mut value_x = x;
        let mut value_w = w;
        if let Some(icon) = ic {
            p.icon(icon, x, y + 29, 16, color, PANEL);
            value_x += 24;
            value_w -= 24;
        }
        let shown = if value.contains('/') || value.contains('\\') {
            p.ellipsize_path(value, 12.5, W::Med, value_w)
        } else {
            value.to_owned()
        };
        let h = p
            .paragraph_height(value_w, 18, &shown, 12.5, W::Med, 3)
            .max(18);
        p.paragraph(value_x, y + 27, value_w, 18, &shown, 12.5, W::Med, color, 3);
        return h + 48;
    }
    let label_w = 150.min(w / 3);
    p.text(x, y + 12, 20, label, 12.5, W::Reg, MUT);
    let vx = x + label_w + 12;
    let vw = w - label_w - 12;
    let mut text_x = vx;
    if let Some(i) = ic {
        p.icon(i, vx, y + 12, 16, color, PANEL);
        text_x += 24;
    }
    let shown = if value.contains('/') || value.contains('\\') {
        p.ellipsize_path(value, 13.0, W::Med, vw - (text_x - vx))
    } else {
        value.to_owned()
    };
    let lh = 20;
    let h = p.paragraph_height(vw - (text_x - vx), lh, &shown, 13.0, W::Med, 3);
    p.paragraph(
        text_x,
        y + 12,
        vw - (text_x - vx),
        lh,
        &shown,
        13.0,
        W::Med,
        color,
        3,
    );
    h.max(20) + 24
}

pub fn game_detail(p: &mut Painter, lay: &Layout, view: &DetailView) -> i32 {
    backdrop(p, lay);
    let (mx, mw) = (lay.mx, lay.mw);
    button(
        p,
        mx,
        26,
        None,
        "account.library",
        Some(Icon::Back),
        Btn::Ghost,
        BG,
        Some(Action::Go(Page::Library)),
    );

    let Some(game) = view.game else {
        empty_state(
            p,
            mx,
            100,
            mw,
            Icon::Info,
            "ui.no_game_selected",
            "ui.return_to_the_library_to",
            Some((
                "ui.back_to_library",
                Action::Go(Page::Library),
                Btn::Secondary,
            )),
        );
        return 420;
    };
    let status = view
        .status
        .clone()
        .unwrap_or_else(|| crate::status::classify(false, game.executable.is_some(), None));
    let ready = status.is_ready();

    // ---- hero geometry
    let hero_y = 84;
    let compact = lay.compact();
    // Hide the side poster on very narrow windows so the title and actions
    // retain the full hero width instead of being squeezed into a thin column.
    let (poster_w, poster_h, pad) = if mw < 420 {
        (0, 0, 16)
    } else if compact {
        (112, 149, 20)
    } else {
        (200, 267, 32)
    };
    let poster_gap = if poster_w == 0 {
        0
    } else if compact {
        16
    } else {
        36
    };
    let cx0 = mx + pad + poster_w + poster_gap;
    let cw = mx + mw - pad - cx0;

    // actions flow (wraps when the hero is narrow)
    struct Act<'a> {
        label: &'a str,
        icon: Icon,
        kind: Btn,
        action: Option<Action>,
    }
    let acts = [
        if ready {
            Act {
                label: "ui.play",
                icon: Icon::Play,
                kind: Btn::Primary,
                action: Some(Action::LaunchGame(view.index)),
            }
        } else {
            Act {
                label: "ui.launch_unavailable",
                icon: Icon::Play,
                kind: Btn::Secondary,
                action: None,
            }
        },
        Act {
            label: "ui.executable",
            icon: Icon::Edit,
            kind: Btn::Secondary,
            action: Some(Action::EditExecutable),
        },
        Act {
            label: "ui.open_folder",
            icon: Icon::Folder,
            kind: Btn::Ghost,
            action: Some(Action::OpenGameFolder(view.index)),
        },
        Act {
            label: "ui.cover",
            icon: Icon::Image,
            kind: Btn::Ghost,
            action: Some(Action::ChangeGameCover),
        },
        Act {
            label: "ui.default",
            icon: Icon::Refresh,
            kind: Btn::Ghost,
            action: Some(Action::ResetGameCover),
        },
        Act {
            label: "ui.remove",
            icon: Icon::Trash,
            kind: Btn::Danger,
            action: Some(Action::RemoveGame(view.index)),
        },
    ];
    let widths: Vec<i32> = acts
        .iter()
        .map(|a| button_width(p, a.label, Some(a.icon)))
        .collect();
    let mut placements = Vec::new();
    let (mut bx, mut brow) = (0, 0);
    for w in &widths {
        if bx > 0 && bx + w > cw {
            bx = 0;
            brow += 1;
        }
        placements.push((bx, brow));
        bx += w + 10;
    }
    let rows = brow + 1;

    // text stack above the buttons
    let title_lines = p.wrap(&game.name, 38.0, W::Disp, cw).len().clamp(1, 2) as i32;
    let metadata = game.catalogue_metadata.as_ref();
    let subtitle = metadata
        .map(|m| {
            [m.developer.as_deref(), m.publisher.as_deref()]
                .iter()
                .flatten()
                .map(|s| s.to_string())
                .collect::<Vec<_>>()
                .join(" · ")
        })
        .filter(|s| !s.is_empty());
    let top_h = 28 + 12 + title_lines * 44 + 8 + if subtitle.is_some() { 30 } else { 0 };
    let hero_h = (poster_h + 2 * pad).max(pad + top_h + 20 + rows * (BTN_H + 10) - 10 + pad);

    // ---- hero background: blurred artwork, darkened
    let artwork_id = game.catalogue_game_id.as_deref().unwrap_or(&game.id);
    p.blurred_cover_banner(artwork_id, &game.id, &game.name, mx, hero_y, mw, hero_h);
    p.gradient(
        mx,
        hero_y,
        mw,
        hero_h,
        90.0,
        &[
            (0.0, Color::rgba(11, 10, 17, 170)),
            (1.0, Color::rgba(11, 10, 17, 120)),
        ],
    );
    p.gradient(
        mx,
        hero_y,
        mw,
        hero_h,
        180.0,
        &[
            (0.0, Color::rgba(11, 10, 17, 0)),
            (1.0, Color::rgba(11, 10, 17, 190)),
        ],
    );
    p.round_corners(mx, hero_y, mw, hero_h, 22, BG);
    p.rrect_line(mx, hero_y, mw, hero_h, 22, alpha(Color::WHITE, 24));

    // poster
    if poster_w > 0 {
        let (px, py) = (mx + pad, hero_y + (hero_h - poster_h) / 2);
        p.shadow(px, py, poster_w, poster_h, 16, 14, 90);
        p.cover_or_placeholder(artwork_id, &game.id, &game.name, px, py, poster_w, poster_h);
        p.round_corners(px, py, poster_w, poster_h, 16, Color::rgb(0x0F, 0x0D, 0x16));
        p.rrect_line(px, py, poster_w, poster_h, 16, alpha(Color::WHITE, 40));
    }

    // chips, title, subtitle
    let mut ty = hero_y + pad;
    let mut chip_x = cx0;
    let platform = p.ellipsize(&game.platform, 12.0, W::Semi, cw / 2);
    let pw = p.width(&platform, 12.0, W::Semi).round() as i32 + 22;
    p.rrect(chip_x, ty, pw, 26, 13, Color::rgba(8, 6, 14, 190));
    p.rrect_line(chip_x, ty, pw, 26, 13, alpha(Color::WHITE, 26));
    p.text(chip_x + 11, ty, 26, &platform, 12.0, W::Semi, Color::WHITE);
    chip_x += pw + 8;
    status_badge(p, chip_x, ty, status.kind);
    ty += 28 + 12;
    p.paragraph(cx0, ty, cw, 44, &game.name, 38.0, W::Disp, Color::WHITE, 2);
    ty += title_lines * 44 + 8;
    if let Some(sub) = &subtitle {
        p.text_fit(cx0, ty, 22, sub, 14.0, W::Med, SOFT, cw);
    }

    // buttons, anchored at the bottom of the hero
    let by0 = hero_y + hero_h - pad - (rows * (BTN_H + 10) - 10);
    for (i, act) in acts.iter().enumerate() {
        let (x_off, row) = placements[i];
        let (x, y) = (cx0 + x_off, by0 + row * (BTN_H + 10));
        if act.action.is_none() {
            button_disabled(p, x, y, act.label, Some(act.icon));
        } else {
            button(
                p,
                x,
                y,
                Some(widths[i]),
                act.label,
                Some(act.icon),
                act.kind,
                Color::rgb(0x12, 0x10, 0x1A),
                act.action,
            );
        }
    }

    // ---- below the hero
    let mut y = hero_y + hero_h + GAP + 4;

    if view.editing_executable {
        let narrow_edit = mw < 420;
        let h = if narrow_edit { 220 } else { 168 };
        panel(p, mx, y, mw, h, 18);
        p.text(
            mx + 24,
            y + 18,
            24,
            "ui.configure_executable",
            16.0,
            W::Semi,
            TXT,
        );
        p.text_fit(
            mx + 24,
            y + 44,
            20,
            "ui.path_relative_to_the_game",
            12.5,
            W::Reg,
            MUT,
            mw - 48,
        );
        let (fx, fy, fw) = (mx + 24, y + 74, mw - 48);
        p.rrect(fx, fy, fw, BTN_H, 12, PANEL_HI);
        p.rrect_line(fx, fy, fw, BTN_H, 12, VIO);
        p.rrect_line(fx + 1, fy + 1, fw - 2, BTN_H - 2, 11, alpha(VIO, 110));
        if view.executable_draft.is_empty() {
            p.text(fx + 14, fy, BTN_H, "bin/game.exe", 13.5, W::Reg, FAINT);
            p.rrect(fx + 14, fy + 11, 2, 18, 1, VIO_HI);
        } else {
            let shown = tail_fit(p, view.executable_draft, 13.5, W::Reg, fw - 40);
            let tw = p
                .text(fx + 14, fy, BTN_H, &shown, 13.5, W::Reg, TXT)
                .round() as i32;
            p.rrect(fx + 15 + tw, fy + 11, 2, 18, 1, VIO_HI);
        }
        let bw = 130;
        if narrow_edit {
            let by = y + 74 + BTN_H + 14;
            button(
                p,
                mx + 24,
                by,
                Some(120),
                "ui.save",
                Some(Icon::Check),
                Btn::Primary,
                PANEL,
                Some(Action::SaveExecutable),
            );
            button(
                p,
                mx + 24,
                by + BTN_H + 8,
                Some(110),
                "ui.cancel",
                None,
                Btn::Ghost,
                PANEL,
                Some(Action::CancelExecutableEdit),
            );
        } else {
            button(
                p,
                mx + mw - 24 - bw,
                y + 74 + BTN_H + 14,
                Some(bw),
                "ui.save",
                Some(Icon::Check),
                Btn::Primary,
                PANEL,
                Some(Action::SaveExecutable),
            );
            button(
                p,
                mx + mw - 24 - bw - 10 - 110,
                y + 74 + BTN_H + 14,
                Some(110),
                "ui.cancel",
                None,
                Btn::Ghost,
                PANEL,
                Some(Action::CancelExecutableEdit),
            );
        }
        y += h + GAP;
    }

    // columns: information on the left, technical details on the right
    let tech_w = if compact { mw } else { 360 };
    let main_w = if compact { mw } else { mw - tech_w - GAP };
    let (lx, rx) = (mx, if compact { mx } else { mx + main_w + GAP });
    let mut ly = y;

    // installation
    {
        let inner = main_w - 48;
        let (exec_text, exec_color) = match game.executable.as_deref() {
            Some(e) => (e.to_owned(), TXT),
            None => ("ui.not_configured".to_owned(), AMBER),
        };
        let (avail_text, avail_color, avail_icon) = match &status.block_reason {
            None => ("ui.ready_to_launch".to_owned(), GREEN, Icon::Check),
            Some(reason) => (reason.clone(), AMBER, Icon::Alert),
        };
        let (dir_text, dir_color, dir_icon) = if status.directory_exists {
            ("ui.present_on_disk", GREEN, Icon::Check)
        } else {
            (
                "ui.unavailable_disk_disconnected_moved_or",
                RED,
                Icon::Alert,
            )
        };
        // Measure first so the panel fits its rows.
        let start = p.hits.len();
        let mut probe = 62;
        let mut tmp_y = 0;
        let _ = (&mut probe, &mut tmp_y);
        let _ = start;
        let rows_h = measure_rows(
            p,
            inner,
            &[
                (game.install_path.as_str(), false),
                (dir_text, true),
                (exec_text.as_str(), false),
                (avail_text.as_str(), true),
            ],
        );
        let h = 58 + rows_h + 8;
        panel(p, lx, ly, main_w, h, 18);
        p.text(lx + 24, ly + 18, 24, "ui.installation", 16.0, W::Semi, TXT);
        let mut ry = ly + 54;
        ry += info_row(
            p,
            lx + 24,
            ry,
            inner,
            true,
            "ui.installation_folder",
            &game.install_path,
            TXT,
            Some(Icon::Folder),
        );
        ry += info_row(
            p,
            lx + 24,
            ry,
            inner,
            false,
            "ui.folder_status",
            dir_text,
            dir_color,
            Some(dir_icon),
        );
        ry += info_row(
            p,
            lx + 24,
            ry,
            inner,
            false,
            "ui.configured_executable",
            &exec_text,
            exec_color,
            None,
        );
        info_row(
            p,
            lx + 24,
            ry,
            inner,
            false,
            "ui.availability",
            &avail_text,
            avail_color,
            Some(avail_icon),
        );
        ly += h + GAP;
    }

    // Additional installation locations are displayed separately from the
    // primary path so users can verify what discovery found without confusing
    // a secondary copy with the directory currently used for launch.
    let secondary_locations = game
        .install_locations
        .iter()
        .filter(|path| !crate::status::same_install_path(path, &game.install_path))
        .collect::<Vec<_>>();
    if !secondary_locations.is_empty() {
        let inner = main_w - 48;
        let secondary_statuses = secondary_locations
            .iter()
            .map(|path| crate::status::status_for_installation(game, path))
            .collect::<Vec<_>>();
        let rows_h = secondary_locations
            .iter()
            .zip(&secondary_statuses)
            .map(|(path, install_status)| {
                measure_rows(p, inner, &[(path.as_str(), false)])
                    + measure_rows(p, inner, &[(install_status.kind.label(), true)])
                    + BTN_H
                    + 8
            })
            .sum::<i32>();
        let h = 58 + rows_h + 8;
        panel(p, lx, ly, main_w, h, 18);
        p.text(
            lx + 24,
            ly + 18,
            24,
            "ui.other_detected_installations",
            16.0,
            W::Semi,
            TXT,
        );
        let mut row_y = ly + 54;
        for (index, (path, install_status)) in secondary_locations
            .iter()
            .zip(&secondary_statuses)
            .enumerate()
        {
            row_y += info_row(
                p,
                lx + 24,
                row_y,
                inner,
                index == 0,
                &crate::locale::tf(
                    "ui.secondary_location",
                    &[("index", &(index + 1).to_string())],
                ),
                path,
                SOFT,
                Some(Icon::Folder),
            );
            let (color, icon) = match install_status.kind {
                crate::status::StatusKind::Ready => (GREEN, Icon::Check),
                crate::status::StatusKind::FolderMissing => (RED, Icon::Alert),
                _ => (AMBER, Icon::Alert),
            };
            row_y += info_row(
                p,
                lx + 24,
                row_y,
                inner,
                false,
                "ui.status_of_this_copy",
                install_status.kind.label(),
                color,
                Some(icon),
            );
            if let Some(location_index) = game
                .install_locations
                .iter()
                .position(|known| crate::status::same_install_path(known, path))
            {
                button(
                    p,
                    lx + 24,
                    row_y + 8,
                    Some(116),
                    "ui.remove",
                    Some(Icon::Trash),
                    Btn::Danger,
                    PANEL,
                    Some(Action::RemoveSecondaryInstallLocation(location_index)),
                );
                row_y += BTN_H + 8;
            }
        }
        ly += h + GAP;
    }

    // Let the user choose which physical copy this launcher entry starts.
    // The primary install remains the default; secondary copies are selectable
    // without changing or moving any game files.
    // Always keep the primary installation first, then append distinct copies.
    // Path comparison follows Windows case-insensitivity and resolves existing
    // aliases, so the same directory is never offered twice.
    let mut install_locations = vec![game.install_path.clone()];
    for path in &game.install_locations {
        if !install_locations
            .iter()
            .any(|known| crate::status::same_install_path(known, path))
        {
            install_locations.push(path.clone());
        }
    }
    if install_locations.len() > 1 {
        // Stack the actions on narrow cards; keep them side by side when
        // there is enough room so long installation paths remain readable.
        let narrow_locations = main_w < 440;
        let row_h = if narrow_locations { 112 } else { 82 };
        let h = 58 + install_locations.len() as i32 * row_h + 8;
        panel(p, lx, ly, main_w, h, 18);
        p.text(
            lx + 24,
            ly + 18,
            24,
            "ui.choose_installation_to_launch",
            16.0,
            W::Semi,
            TXT,
        );
        for (index, path) in install_locations.iter().enumerate() {
            let row_y = ly + 54 + index as i32 * row_h;
            p.text_fit(lx + 24, row_y, 24, path, 12.5, W::Med, SOFT, main_w - 48);
            let selected = view.selected_install_path == Some(path.as_str());
            button(
                p,
                lx + 24,
                row_y + 30,
                Some(112),
                if selected { "ui.selected" } else { "ui.use" },
                if selected {
                    Some(Icon::Check)
                } else {
                    Some(Icon::Folder)
                },
                if selected {
                    Btn::Primary
                } else {
                    Btn::Secondary
                },
                PANEL,
                if selected {
                    None
                } else {
                    Some(Action::SelectInstallLocation(index))
                },
            );
            if index > 0 {
                if std::path::Path::new(path).is_dir() {
                    button(
                        p,
                        if narrow_locations { lx + 24 } else { lx + 144 },
                        row_y + if narrow_locations { 62 } else { 30 },
                        Some(154),
                        "ui.set_as_primary",
                        Some(Icon::Check),
                        Btn::Ghost,
                        PANEL,
                        Some(Action::SetPrimaryInstallLocation(index)),
                    );
                } else {
                    button_disabled(
                        p,
                        if narrow_locations { lx + 24 } else { lx + 144 },
                        row_y + if narrow_locations { 62 } else { 30 },
                        "ui.folder_missing",
                        None,
                    );
                }
            }
        }
        ly += h + GAP;
    }

    // about
    {
        let inner = main_w - 48;
        let genres: Vec<&str> = metadata
            .map(|m| m.genres.iter().map(String::as_str).collect())
            .unwrap_or_default();
        let description = metadata
            .and_then(|m| m.description.as_deref())
            .filter(|d| !d.trim().is_empty());
        let mut h = 58;
        if metadata.is_some() {
            h += 3 * 44 - 8;
            if !genres.is_empty() {
                h += 50;
            }
            if let Some(d) = description {
                h += 22 + p.paragraph_height(inner, 22, d, 13.0, W::Reg, 12) + 8;
            }
            h += 12;
        } else {
            h += 56;
        }
        panel(p, lx, ly, main_w, h, 18);
        p.text(lx + 24, ly + 18, 24, "ui.about", 16.0, W::Semi, TXT);
        let mut ay = ly + 54;
        if let Some(m) = metadata {
            ay += info_row(
                p,
                lx + 24,
                ay,
                inner,
                true,
                "ui.developer",
                m.developer.as_deref().unwrap_or("ui.not_provided"),
                if m.developer.is_some() { TXT } else { FAINT },
                None,
            )
            .max(44);
            ay += info_row(
                p,
                lx + 24,
                ay,
                inner,
                false,
                "ui.publisher",
                m.publisher.as_deref().unwrap_or("ui.not_provided"),
                if m.publisher.is_some() { TXT } else { FAINT },
                None,
            )
            .max(44);
            ay += info_row(
                p,
                lx + 24,
                ay,
                inner,
                false,
                "ui.release_date",
                m.release_date.as_deref().unwrap_or("ui.not_provided_2"),
                if m.release_date.is_some() { TXT } else { FAINT },
                None,
            )
            .max(44);
            if !genres.is_empty() {
                ay += 10;
                let mut gx = lx + 24;
                for genre in genres.iter().take(8) {
                    let gw = p.width(genre, 12.0, W::Med).round() as i32 + 24;
                    if gx + gw > lx + 24 + inner {
                        break;
                    }
                    p.rrect(gx, ay, gw, 28, 14, ACT);
                    p.rrect_line(gx, ay, gw, 28, 14, alpha(VIO, 70));
                    p.text(gx + 12, ay, 28, genre, 12.0, W::Med, VIO_HI);
                    gx += gw + 8;
                }
                ay += 40;
            }
            if let Some(d) = description {
                ay += 12;
                p.paragraph(lx + 24, ay, inner, 22, d, 13.0, W::Reg, SOFT, 12);
            }
        } else {
            p.icon(Icon::Info, lx + 24, ay + 6, 18, FAINT, PANEL);
            p.text_fit(
                lx + 52,
                ay,
                30,
                "ui.no_catalogue_metadata_is_associated",
                13.0,
                W::Reg,
                MUT,
                inner - 28,
            );
        }
        ly += h + GAP;
    }

    // technical details
    let mut ry = if compact { ly } else { y };
    {
        let inner = tech_w - 48;
        let rows: [(&str, String); 3] = [
            (
                "ui.amethys_game_id",
                game.catalogue_game_id
                    .clone()
                    .unwrap_or_else(|| "ui.not_assigned".to_owned()),
            ),
            ("ui.local_installation_id", game.id.clone()),
            (
                "ui.platform_identifier",
                game.platform_id
                    .clone()
                    .unwrap_or_else(|| "ui.not_provided_3".to_owned()),
            ),
        ];
        let h = 80 + rows.len() as i32 * 54 + 10;
        panel(p, rx, ry, tech_w, h, 18);
        p.text(
            rx + 24,
            ry + 18,
            24,
            "ui.technical_details",
            16.0,
            W::Semi,
            TXT,
        );
        p.text_fit(
            rx + 24,
            ry + 42,
            18,
            "ui.for_diagnostics_and_support",
            12.0,
            W::Reg,
            FAINT,
            inner,
        );
        let mut ty = ry + 76;
        for (i, (label, value)) in rows.iter().enumerate() {
            if i > 0 {
                p.fill(rx + 24, ty - 6, inner, 1, alpha(Color::WHITE, 12));
            }
            p.text(rx + 24, ty, 18, label, 11.5, W::Reg, FAINT);
            p.text_fit(rx + 24, ty + 20, 20, value, 12.5, W::Med, SOFT, inner);
            ty += 54;
        }
        ry += h + GAP;
    }
    ly.max(ry) + 30
}

/// Height of the rows `info_row` would draw, without drawing them.
fn measure_rows(p: &mut Painter, inner: i32, rows: &[(&str, bool)]) -> i32 {
    if inner < 280 {
        return rows
            .iter()
            .map(|(value, has_icon)| {
                let width = inner - if *has_icon { 24 } else { 0 };
                let shown = if value.contains('/') || value.contains('\\') {
                    p.ellipsize_path(value, 12.5, W::Med, width)
                } else {
                    (*value).to_owned()
                };
                p.paragraph_height(width, 18, &shown, 12.5, W::Med, 3)
                    .max(18)
                    + 48
            })
            .sum();
    }
    let label_w = 150.min(inner / 3);
    let vw = inner - label_w - 12;
    rows.iter()
        .map(|(value, has_icon)| {
            let width = vw
                - if *has_icon || value.contains('/') || value.contains('\\') {
                    24
                } else {
                    0
                };
            let shown = if value.contains('/') || value.contains('\\') {
                p.ellipsize_path(value, 13.0, W::Med, width)
            } else {
                (*value).to_owned()
            };
            p.paragraph_height(width, 20, &shown, 13.0, W::Med, 3)
                .max(20)
                + 24
        })
        .sum()
}

// ------------------------------------------------------------------- store
/// Common catalogue genres exposed as exact filters supported by the index.
pub const STORE_GENRE_FILTERS: [&str; 8] = [
    "Action",
    "Adventure",
    "Indie",
    "Puzzle",
    "Racing",
    "ui.role_playing_rpg",
    "Shooter",
    "Strategy",
];

pub struct StoreView<'a> {
    pub query: &'a str,
    pub focused: bool,
    pub results: &'a [IpcCatalogSearchEntry],
    pub result_limit: usize,
    /// 0 = all genres; 1..=STORE_GENRE_FILTERS.len() selects one exact genre.
    pub genre_filter: usize,
    pub sort_by_name: bool,
    pub recommended: bool,
    pub loading: bool,
    pub catalog_version: Option<&'a str>,
    pub game_count: Option<u64>,
    pub offline: bool,
    pub error: Option<&'a str>,
    pub detail: Option<&'a IpcCatalogGameDetail>,
    /// Interface language's formatting locale.
    pub locale: usize,
    /// Preferred ISO-4217 currency, independent from interface language.
    pub currency: &'a str,
    /// Country used to select an exact regional price snapshot.
    pub country: &'a str,
}

fn store_empty_state_labels(
    query: &str,
    recommended: bool,
    genre_filter: usize,
) -> (&'static str, &'static str) {
    if !query.trim().is_empty() {
        ("ui.no_games_found", "ui.try_another_title")
    } else if genre_filter != 0 {
        ("ui.no_games_in_this_genre", "ui.try_another_genre_or_clear")
    } else if recommended {
        (
            "ui.no_personalised_recommendations",
            "ui.search_to_browse_the_catalogue",
        )
    } else {
        (
            "ui.the_catalogue_is_ready_to",
            "ui.sync_the_catalogue_to_load",
        )
    }
}

fn store_status_label(
    loading: bool,
    offline: bool,
    catalog_version: Option<&str>,
    game_count: Option<u64>,
    locale: usize,
) -> String {
    let translate = |key: &str| crate::locale::translate(key, locale);
    if loading {
        translate("ui.updating_the_store")
    } else if offline {
        match (catalog_version, game_count) {
            (Some(version), Some(count)) => translate("ui.local_catalogue_offline_version_games")
                .replace("{version}", version)
                .replace("{count}", &count.to_string()),
            _ => translate("ui.local_catalogue_offline"),
        }
    } else if let (Some(version), Some(count)) = (catalog_version, game_count) {
        translate("ui.catalogue_games")
            .replace("{version}", version)
            .replace("{count}", &count.to_string())
    } else {
        translate("ui.amethys_catalogue")
    }
}

/// Search stays in the same position for the initial paint and incremental key redraws.
const STORE_SEARCH_Y: i32 = 112;

/// Redraws only the store search control over the already-rendered page.
/// Search box geometry: in the header row on wide windows, full width below
/// the header on compact ones. Shared by the full paint and key redraws.
fn store_search_rect(lay: &Layout) -> (i32, i32, i32) {
    if lay.compact() {
        (lay.mx, STORE_SEARCH_Y, lay.mw.max(120))
    } else {
        let w = 360.min(lay.mw / 3);
        (lay.mx + lay.mw - w, STORE_HEADER_Y, w)
    }
}

/// Top of the storefront header row.
const STORE_HEADER_Y: i32 = 26;

pub fn redraw_store_search(p: &mut Painter, lay: &Layout, query: &str, focused: bool) {
    let (x, y, search_w) = store_search_rect(lay);
    p.rrect(x, y, search_w, BTN_H, 12, PANEL_HI);
    if focused {
        p.rrect_line(x, y, search_w, BTN_H, 12, VIO);
        p.rrect_line(x + 1, y + 1, search_w - 2, BTN_H - 2, 11, alpha(VIO, 120));
    } else {
        p.rrect_line(x, y, search_w, BTN_H, 12, alpha(Color::WHITE, 24));
    }
    p.icon(
        Icon::Search,
        x + 14,
        y + 12,
        16,
        if focused { VIO_HI } else { MUT },
        PANEL_HI,
    );
    if query.is_empty() {
        p.text(
            x + 42,
            y,
            BTN_H,
            "ui.search_for_a_game",
            13.5,
            W::Reg,
            FAINT,
        );
        if focused {
            p.rrect(x + 42, y + 11, 2, 18, 1, VIO_HI);
        }
    } else {
        let max_w = search_w - 44 - 14 - 34;
        let shown = tail_fit(p, query, 13.5, W::Reg, max_w);
        let tw = p.text(x + 42, y, BTN_H, &shown, 13.5, W::Reg, TXT).round() as i32;
        if focused {
            p.rrect(x + 43 + tw, y + 11, 2, 18, 1, VIO_HI);
        }
        p.icon(Icon::Close, x + search_w - 30, y + 12, 16, MUT, PANEL_HI);
    }
    p.hit_with(
        x,
        y,
        search_w,
        BTN_H,
        12,
        Action::FocusStoreSearch,
        false,
        Hover::Glow,
    );
    if !query.is_empty() {
        p.hit_with(
            x + search_w - 36,
            y + 6,
            28,
            28,
            14,
            Action::ClearStoreSearch,
            false,
            Hover::Glow,
        );
    }
}

fn render_store_genre_shelves(
    p: &mut Painter,
    lay: &Layout,
    results: &[IpcCatalogSearchEntry],
    locale: usize,
    start_y: i32,
) -> i32 {
    let (mx, mw) = (lay.mx, lay.mw);
    let compact = lay.compact();
    let mut y = start_y;
    let mut rendered = 0usize;

    for genre in STORE_GENRE_FILTERS {
        let games = results
            .iter()
            .filter(|game| {
                game.genres
                    .iter()
                    .any(|candidate| candidate.eq_ignore_ascii_case(genre))
            })
            .take(4)
            .collect::<Vec<_>>();
        if games.len() < 2 {
            continue;
        }

        if rendered == 0 {
            p.text(mx, y, 24, "ui.collections", 19.0, W::Semi, TXT);
            y += 34;
        }
        p.text(mx, y, 22, genre, 15.0, W::Semi, SOFT);
        let game_count =
            crate::locale::translate("ui.games", locale).replace("{}", &games.len().to_string());
        p.text_right(mx + mw, y, 22, &game_count, 11.5, W::Med, MUT);
        y += 30;

        let columns = lay.columns().min(if compact { 2 } else { 4 }).max(1);
        let gap = 12;
        let card_w = (mw - gap * (columns - 1)) / columns;
        let art_h = (card_w * 3 / 4).clamp(92, 150);
        let card_h = art_h + 62;
        for (index, game) in games.iter().enumerate() {
            let col = index as i32 % columns;
            let row = index as i32 / columns;
            let x = mx + col * (card_w + gap);
            let cy = y + row * (card_h + gap);
            panel(p, x, cy, card_w, card_h, 13);
            p.cover_or_placeholder(
                &game.amethys_id.to_string(),
                "",
                &game.name,
                x + 1,
                cy + 1,
                card_w - 2,
                art_h,
            );
            p.scrim(x + 1, cy + 1, card_w - 2, art_h, 0.32, 150);
            p.round_corners(x + 1, cy + 1, card_w - 2, art_h, 12, PANEL);
            p.text_fit(
                x + 10,
                cy + art_h + 8,
                20,
                &game.name,
                12.0,
                W::Semi,
                TXT,
                card_w - 20,
            );
            p.hit_with(
                x,
                cy,
                card_w,
                card_h,
                13,
                Action::SelectCatalogGame(game.amethys_id),
                false,
                Hover::Card,
            );
        }
        let rows = (games.len() as i32 + columns - 1) / columns;
        y += rows * (card_h + gap) + 18;
        rendered += 1;
        if rendered == 3 {
            break;
        }
    }

    if rendered > 0 {
        y += 4;
    }
    y
}

pub fn store(p: &mut Painter, lay: &Layout, view: &StoreView<'_>) -> i32 {
    backdrop(p, lay);
    let (mx, mw) = (lay.mx, lay.mw);
    let compact = lay.compact();

    // Storefront header: the catalogue is the primary destination; offers are
    // a separate destination, not a mode hidden inside a product page.
    p.text(mx, 24, 42, "ui.store", 34.0, W::Disp, TXT);
    let status = store_status_label(
        view.loading,
        view.offline,
        view.catalog_version,
        view.game_count,
        view.locale,
    );
    if !compact {
        p.text(mx, 66, 22, &status, 12.5, W::Reg, MUT);
    }

    // Search remains fixed in the same position so incremental text redraws
    // can update it without repainting the full catalogue artwork.
    redraw_store_search(p, lay, view.query, view.focused);

    let mut y = if compact {
        STORE_SEARCH_Y + BTN_H + 22
    } else {
        104
    };
    if view.query.trim().is_empty() {
        if let Some(featured) = view.results.first() {
            // Editorial hero: use the game's real artwork as a subdued wide
            // backdrop and a separate portrait cover. This gives the Store a
            // storefront identity instead of looking like a product detail.
            let hero_h = if compact { 250 } else { 268 };
            let poster_w = if mw < 460 {
                0
            } else if compact {
                120
            } else {
                150
            };
            p.blurred_cover_banner(
                &featured.amethys_id.to_string(),
                "",
                &featured.name,
                mx,
                y,
                mw,
                hero_h,
            );
            p.gradient(
                mx,
                y,
                mw,
                hero_h,
                90.0,
                &[
                    (0.0, Color::rgba(10, 8, 16, 218)),
                    (0.62, Color::rgba(10, 8, 16, 155)),
                    (1.0, Color::rgba(10, 8, 16, 95)),
                ],
            );
            p.gradient(
                mx,
                y,
                mw,
                hero_h,
                180.0,
                &[
                    (0.0, Color::rgba(10, 8, 16, 30)),
                    (1.0, Color::rgba(10, 8, 16, 205)),
                ],
            );
            p.round_corners(mx, y, mw, hero_h, 22, BG);

            // Portrait cover on the left, editorial text next to it, price
            // slot and call to action aligned on the far right.
            let poster_x = mx + 26;
            let poster_h = if poster_w > 0 { poster_w * 4 / 3 } else { 0 };
            let poster_y = y + hero_h - poster_h - 26;
            if poster_w > 0 {
                p.shadow(poster_x, poster_y, poster_w, poster_h, 14, 12, 72);
                p.cover_or_placeholder(
                    &featured.amethys_id.to_string(),
                    "",
                    &featured.name,
                    poster_x,
                    poster_y,
                    poster_w,
                    poster_h,
                );
                p.round_corners(poster_x, poster_y, poster_w, poster_h, 14, BG);
                p.rrect_line(
                    poster_x,
                    poster_y,
                    poster_w,
                    poster_h,
                    14,
                    alpha(Color::WHITE, 42),
                );
            }

            let cta_label = if compact {
                "ui.discover"
            } else {
                "ui.view_game"
            };
            let cta_width = button_width(p, cta_label, Some(Icon::Search));
            let slot = crate::prices::best_price_with_regional(
                featured.amethys_id,
                &featured.prices,
                &featured.promotions,
                view.country,
                view.currency,
                view.locale,
            );
            let price_text = if slot.is_available() {
                price_label(&slot, view.locale)
            } else {
                "ui.price_coming_soon".to_owned()
            };
            let price_w = p.width(&price_text, 12.5, W::Semi).round() as i32 + 26;
            let actions_w = cta_width + 12 + price_w;
            let actions_y = y + hero_h - 26 - BTN_H;
            let wide_actions = !compact && mw >= 760;

            let text_x = if poster_w > 0 {
                poster_x + poster_w + 24
            } else {
                mx + 26
            };
            let text_right = if wide_actions {
                mx + mw - 26 - actions_w - 24
            } else {
                mx + mw - 26
            };
            let text_w = (text_right - text_x).max(120);
            let text_y = y + 26;
            chip(
                p,
                text_x,
                text_y,
                if view.recommended {
                    "ui.picked_for_you"
                } else {
                    "ui.featured"
                },
                text_w.min(170),
            );
            p.paragraph(
                text_x,
                text_y + 40,
                text_w,
                if compact { 30 } else { 42 },
                &featured.name,
                if compact { 24.0 } else { 34.0 },
                W::Disp,
                Color::WHITE,
                2,
            );
            let name_h = p.paragraph_height(
                text_w,
                if compact { 30 } else { 42 },
                &featured.name,
                if compact { 24.0 } else { 34.0 },
                W::Disp,
                2,
            );
            p.paragraph(
                text_x,
                text_y + 48 + name_h,
                text_w,
                20,
                if view.recommended {
                    "ui.based_on_the_genres_in"
                } else {
                    "ui.catalogue_and_official_stores"
                },
                12.5,
                W::Reg,
                SOFT,
                2,
            );
            // Real catalogue genres as outlined tags.
            let mut tag_x = text_x;
            let tag_y = text_y + 82 + name_h;
            for genre in featured.genres.iter().take(4) {
                let tag_w = p.width(genre, 11.5, W::Med).round() as i32 + 22;
                if tag_x + tag_w > text_x + text_w {
                    break;
                }
                p.rrect_line(tag_x, tag_y, tag_w, 26, 13, alpha(Color::WHITE, 55));
                p.text_center(tag_x, tag_w, tag_y, 26, genre, 11.5, W::Med, SOFT);
                tag_x += tag_w + 8;
            }

            p.hit_with(
                mx,
                y,
                mw,
                hero_h,
                22,
                Action::SelectCatalogGame(featured.amethys_id),
                false,
                Hover::Card,
            );
            let (price_x, cta_x) = if wide_actions {
                let cta_x = mx + mw - 26 - cta_width;
                (cta_x - 12 - price_w, cta_x)
            } else {
                (text_x, text_x + price_w + 12)
            };
            let fits = cta_x + cta_width <= mx + mw - 12;
            if fits {
                if slot.is_available() {
                    p.rrect(
                        price_x,
                        actions_y,
                        price_w,
                        BTN_H,
                        12,
                        alpha(Color::BLACK, 120),
                    );
                } else {
                    p.rrect_line(
                        price_x,
                        actions_y,
                        price_w,
                        BTN_H,
                        12,
                        alpha(Color::WHITE, 60),
                    );
                }
                p.text_center(
                    price_x,
                    price_w,
                    actions_y,
                    BTN_H,
                    &price_text,
                    12.5,
                    W::Semi,
                    if slot.is_available() { TXT } else { SOFT },
                );
            }
            button(
                p,
                if fits { cta_x } else { text_x },
                actions_y,
                Some(cta_width),
                cta_label,
                Some(Icon::Search),
                Btn::Primary,
                PANEL,
                Some(Action::SelectCatalogGame(featured.amethys_id)),
            );
            y += hero_h + 28;
        }

        // A proper discovery landing page has an editorial section heading
        // before the catalogue controls; search results use a leaner layout.
        let heading = if view.recommended {
            "ui.recommended_for_you"
        } else {
            "ui.pc_games"
        };
        let subtitle = if view.recommended {
            "ui.based_on_your_library"
        } else {
            "ui.amethys_catalogue_games"
        };
        // Heading and subtitle share one line so a full row of games stays
        // visible under the hero on 16:9 / 16:10 screens.
        let heading_w = p.text(mx, y, 30, heading, 21.0, W::Semi, TXT).round() as i32;
        if !compact {
            p.text_fit(
                mx + heading_w + 14,
                y + 4,
                26,
                subtitle,
                12.5,
                W::Reg,
                MUT,
                (mw - heading_w - 14 - 16).max(0),
            );
        } else {
            p.text_fit(mx, y + 30, 20, subtitle, 12.5, W::Reg, MUT, mw);
        }
        y += if compact { 58 } else { 46 };
    } else {
        p.text(mx, y, 25, "ui.search_results", 20.0, W::Semi, TXT);
        p.text(
            mx,
            y + 28,
            20,
            &format!(
                "{} {}",
                view.results.len(),
                crate::locale::translate(
                    if view.results.len() > 1 {
                        "ui.games_found"
                    } else {
                        "ui.game_found"
                    },
                    view.locale,
                ),
            ),
            12.5,
            W::Reg,
            MUT,
        );
        y += 58;
    }

    // The landing page includes genuine catalogue collections derived from
    // the metadata returned by Core. Search/filter views stay focused.

    // Browse by genre: « Tous les jeux » then the exact catalogue genres on
    // one line, with sort/clear controls on the right of the first line.
    let sort_label = if view.sort_by_name {
        "A–Z"
    } else {
        "ui.relevance"
    };
    let sort_w = button_width(p, sort_label, None);
    let has_filters = view.genre_filter != 0 || view.sort_by_name;
    let clear_w = if has_filters {
        button_width(p, "ui.clear", None) + 8
    } else {
        0
    };
    let controls_w = sort_w + clear_w;
    let first_row_end = mx + mw - controls_w - 12;
    let mut genre_x = mx;
    let mut genre_y = y;
    let filters = std::iter::once(("ui.all_games", 0usize)).chain(
        STORE_GENRE_FILTERS
            .iter()
            .enumerate()
            .map(|(index, genre)| (*genre, index + 1)),
    );
    for (label, index) in filters {
        let width = p.width(label, 13.0, W::Semi).round() as i32 + 32;
        let row_end = if genre_y == y { first_row_end } else { mx + mw };
        if genre_x + width > row_end && genre_x > mx {
            genre_x = mx;
            genre_y += 42;
        }
        genre_x += pill(
            p,
            genre_x,
            genre_y,
            label,
            None,
            view.genre_filter == index,
            Action::SetStoreGenre(index),
        ) + 8;
    }
    if has_filters {
        button(
            p,
            mx + mw - controls_w,
            y,
            Some(clear_w - 8),
            "ui.clear",
            None,
            Btn::Ghost,
            PANEL,
            Some(Action::ClearStoreFilters),
        );
    }
    button(
        p,
        mx + mw - sort_w,
        y,
        Some(sort_w),
        sort_label,
        None,
        Btn::Secondary,
        PANEL,
        Some(Action::ToggleStoreSort),
    );
    y = genre_y + BTN_H + 20;

    if let Some(error) = view.error {
        panel(p, mx, y, mw, 150, 16);
        p.text(
            mx + 20,
            y + 14,
            22,
            "ui.catalogue_unavailable",
            16.0,
            W::Semi,
            AMBER,
        );
        p.paragraph(mx + 20, y + 44, mw - 40, 19, error, 12.5, W::Reg, SOFT, 3);
        button(
            p,
            mx + mw - 144,
            y + 108,
            Some(124),
            "ui.retry",
            Some(Icon::Refresh),
            Btn::Secondary,
            PANEL,
            Some(Action::SyncMasterCatalog),
        );
        y += 166;
    }

    if view.results.is_empty() && !view.loading && view.error.is_none() {
        panel(p, mx, y, mw, 116, 18);
        let (empty_title, empty_description) =
            store_empty_state_labels(view.query, view.recommended, view.genre_filter);
        p.text(mx + 20, y + 18, 26, empty_title, 17.0, W::Semi, TXT);
        p.paragraph(
            mx + 20,
            y + 52,
            mw - 40,
            20,
            empty_description,
            12.5,
            W::Reg,
            MUT,
            3,
        );
        y += 132;
    }

    // Product cards: framed cover, title, genres and price slot. Up to six
    // columns so a full row is visible under the hero on 16:9 / 16:10.
    let gap = 18;
    let min_card_w = if compact { 150 } else { 170 };
    let cols = ((mw + gap) / (min_card_w + gap)).clamp(1, 6);
    let card_w = (mw - gap * (cols - 1)) / cols;
    let pad = 10;
    let text_h = 84;
    // On the landing page, shorten the artwork if needed so the first row of
    // cards (cover, title and price) fits entirely in the window.
    let fit_h = lay.h - y - text_h - pad - 16;
    let full_art = (card_w - pad * 2) * 4 / 3;
    let art_h = if view.query.trim().is_empty() {
        full_art.min(fit_h).max(150)
    } else {
        full_art.max(150)
    };
    let card_h = pad + art_h + text_h;
    let mut displayed = 0usize;
    for (index, game) in view.results.iter().enumerate() {
        if view.query.trim().is_empty() && index == 0 {
            continue;
        }
        let col = displayed as i32 % cols;
        let row = displayed as i32 / cols;
        let x = mx + col * (card_w + gap);
        let cy = y + row * (card_h + gap);
        p.rrect(x, cy, card_w, card_h, 14, PANEL);
        p.rrect_line(x, cy, card_w, card_h, 14, alpha(Color::WHITE, 16));
        let art_x = x + pad;
        let art_w = card_w - pad * 2;
        p.cover_or_placeholder(
            &game.amethys_id.to_string(),
            "",
            &game.name,
            art_x,
            cy + pad,
            art_w,
            art_h,
        );
        p.round_corners(art_x, cy + pad, art_w, art_h, 10, PANEL);
        let tx = x + pad + 4;
        let tw = card_w - (pad + 4) * 2;
        let ty = cy + pad + art_h + 10;
        p.text_fit(tx, ty, 20, &game.name, 14.0, W::Semi, TXT, tw);
        let subtitle = if game.genres.is_empty() {
            "ui.pc_game".to_owned()
        } else {
            game.genres
                .iter()
                .take(2)
                .cloned()
                .collect::<Vec<_>>()
                .join(" · ")
        };
        p.text_fit(tx, ty + 22, 18, &subtitle, 11.5, W::Reg, MUT, tw);

        // Prefer a verified regional price; fall back only to a verified promotion.
        let slot = crate::prices::best_price_with_regional(
            game.amethys_id,
            &game.prices,
            &game.promotions,
            view.country,
            view.currency,
            view.locale,
        );
        let price = price_label(&slot, view.locale);
        let row_y = ty + 46;
        p.text(
            tx,
            row_y,
            22,
            &price,
            13.0,
            W::Semi,
            if slot.is_available() { TXT } else { FAINT },
        );
        let tag = match (slot.discount_percent(), slot.region_country.as_deref()) {
            (Some(percent), _) => {
                crate::locale::tf("ui.text_2", &[("percent", &(percent).to_string())])
            }
            (None, Some(country)) if slot.is_available() => {
                crate::locale::translate("ui.verified_price_3", view.locale)
                    .replace("{country}", country)
            }
            (None, _) if slot.is_available() => {
                crate::locale::translate("ui.verified_offer", view.locale)
            }
            (None, _) => "ui.price_coming_soon_2".to_owned(),
        };
        let tag_w = p.width(&tag, 10.5, W::Med).round() as i32 + 14;
        let tag_x = tx + tw - tag_w;
        if slot.discount_percent().is_some() {
            p.rrect(tag_x, row_y + 1, tag_w, 20, 6, GREEN_DARK);
            p.text_center(tag_x, tag_w, row_y + 1, 20, &tag, 10.5, W::Semi, GREEN);
        } else {
            p.rrect_line(tag_x, row_y + 1, tag_w, 20, 6, LINE);
            p.text_center(tag_x, tag_w, row_y + 1, 20, &tag, 10.5, W::Med, MUT);
        }
        p.hit_with(
            x,
            cy,
            card_w,
            card_h,
            14,
            Action::SelectCatalogGame(game.amethys_id),
            false,
            Hover::Card,
        );
        displayed += 1;
        if displayed >= view.result_limit {
            break;
        }
    }

    let rows = (displayed as i32 + cols - 1) / cols;
    y += rows * (card_h + gap) + 24;
    if view.results.len() >= view.result_limit && view.result_limit < 500 {
        let button_w = 184;
        let button_x = mx + (mw - button_w) / 2;
        if view.loading {
            button_disabled(p, button_x, y, "ui.loading", None);
        } else {
            button(
                p,
                button_x,
                y,
                Some(button_w),
                "ui.load_more_games",
                None,
                Btn::Secondary,
                PANEL,
                Some(Action::ShowMoreStore),
            );
        }
        y += 58;
    } else if view.results.len() >= 500 {
        p.text_fit(
            mx,
            y,
            20,
            "ui.display_limited_to_500_games",
            12.0,
            W::Reg,
            MUT,
            mw,
        );
        y += 28;
    }
    // Data-driven genre shelves come after the main grid on the landing page.
    if view.query.trim().is_empty() && view.genre_filter == 0 && !view.results.is_empty() {
        y = render_store_genre_shelves(p, lay, view.results, view.locale, y + 12);
    }
    y + 24
}

/// Dedicated product page for a game in the global store catalogue.
/// It deliberately does not use the local-installation detail view.
fn product_store_cta_label(has_store_records: bool, has_valid_url: bool) -> &'static str {
    if has_valid_url {
        "ui.find_game"
    } else if has_store_records {
        "ui.no_official_link_available"
    } else {
        "ui.no_stores_listed"
    }
}

/// Readable store name when the catalogue gives none: the catalogue's own
/// identifier, de-slugged (`epic-games` → `Epic Games`). No store list here.
/// Resolve a product CTA without ever sending a user to a different
/// retailer than the one whose verified price is displayed.
fn store_has_valid_product_identity(store: &IpcCatalogStoreIdentity) -> bool {
    store
        .external_id
        .as_deref()
        .is_some_and(|external_id| !external_id.trim().is_empty())
        && store
            .url
            .as_deref()
            .is_some_and(|url| !url.trim().is_empty())
}

fn store_action_index(
    stores: &[IpcCatalogStoreIdentity],
    selected_store: Option<&str>,
) -> Option<usize> {
    match selected_store {
        Some(selected) => stores.iter().position(|store| {
            store.store.eq_ignore_ascii_case(selected) && store_has_valid_product_identity(store)
        }),
        None => stores.iter().position(store_has_valid_product_identity),
    }
}

fn store_display_name(key: &str) -> String {
    key.split(['-', '_'])
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(_) if part.len() <= 3 => part.to_uppercase(),
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Text shown in a price area: the formatted price, or an empty-slot dash.
fn price_label(slot: &crate::prices::PriceSlot, locale: usize) -> String {
    let value = if slot.is_free() {
        "ui.free".to_owned()
    } else {
        match slot.current_minor.filter(|_| slot.is_available()) {
            Some(minor) => crate::locale::format_price_with_exponent(
                minor,
                &slot.currency,
                slot.minor_unit_exponent,
                locale,
            ),
            None => format!(
                "— {}",
                crate::locale::format_price(0, &slot.currency, locale)
                    .replace(['0', ',', '.'], "")
                    .trim()
            ),
        }
    };
    if slot.simulated {
        crate::locale::tf("ui.simulation", &[("value", &(value).to_string())])
    } else {
        value
    }
}

/// Draws `label` struck through (regular price next to a discount).
fn struck_text(p: &mut Painter, x: i32, y: i32, lh: i32, label: &str, size: f32, c: Color) -> i32 {
    let w = p.text(x, y, lh, label, size, W::Med, c).round() as i32;
    p.fill(x, y + lh / 2, w, 1, c);
    w
}

/// Independent preferences used to select published regional prices.
#[derive(Debug, Clone, Copy)]
pub struct PricePreferences<'a> {
    pub currency: &'a str,
    pub country: &'a str,
}

/// Large « Meilleur prix » card of the product page. Returns its height.
fn best_price_card(
    p: &mut Painter,
    x: i32,
    y: i32,
    w: i32,
    detail: &IpcCatalogGameDetail,
    locale: usize,
    preferences: PricePreferences<'_>,
) -> i32 {
    let slot = crate::prices::best_price_with_regional(
        detail.amethys_id,
        &detail.prices,
        &detail.promotions,
        preferences.country,
        preferences.currency,
        locale,
    );
    let available = slot.is_available();
    let h = if available { 300 } else { 340 };
    panel(p, x, y, w, h, 20);
    let ix = x + 26;
    let iw = w - 52;
    let price_heading = if slot.region_country.is_some() {
        "ui.verified_regional_price"
    } else {
        "ui.available_offer"
    };
    p.text(ix, y + 22, 18, price_heading, 11.0, W::Semi, MUT);
    let locale_label = match slot.region_country.as_deref() {
        Some(country) => crate::locale::tf(
            "ui.text",
            &[("country", country), ("currency", &slot.currency)],
        ),
        None => crate::locale::tf(
            "ui.offre_non_regionale",
            &[("n1", &(preferences.country).to_string())],
        ),
    };
    let chip_w = (p.width(&locale_label, 11.0, W::Med).round() as i32 + 22).min(iw - 130);
    p.rrect_line(x + w - 26 - chip_w, y + 18, chip_w, 26, 7, LINE);
    p.text_fit(
        x + w - 16 - chip_w,
        y + 18,
        26,
        &locale_label,
        11.0,
        W::Med,
        MUT,
        chip_w - 20,
    );

    let price = price_label(&slot, locale);
    let price_w = p
        .text(
            ix,
            y + 58,
            64,
            &price,
            46.0,
            W::Disp,
            if available { TXT } else { FAINT },
        )
        .round() as i32;
    let mut after = ix + price_w + 16;
    if let Some(regular) = slot
        .regular_minor
        .filter(|regular| Some(*regular) != slot.current_minor)
    {
        let regular = crate::locale::format_price_with_exponent(
            regular,
            &slot.currency,
            slot.minor_unit_exponent,
            locale,
        );
        after += struck_text(p, after, y + 80, 24, &regular, 15.0, MUT) + 12;
    }
    if let Some(percent) = slot.discount_percent() {
        let label = crate::locale::tf("ui.text_2", &[("percent", &(percent).to_string())]);
        let lw = p.width(&label, 12.5, W::Semi).round() as i32 + 18;
        p.rrect(after, y + 80, lw, 26, 7, GREEN_DARK);
        p.text_center(after, lw, y + 80, 26, &label, 12.5, W::Semi, GREEN);
    }

    let mut cy = y + 138;
    if !available {
        p.rrect(ix, cy, iw, 54, 10, PANEL_HI);
        p.icon(Icon::Info, ix + 14, cy + 17, 18, VIO_HI, PANEL_HI);
        p.paragraph(
            ix + 44,
            cy + 9,
            iw - 56,
            18,
            "ui.no_verified_price_is_available",
            12.0,
            W::Reg,
            SOFT,
            2,
        );
        cy += 70;
    }

    let col_w = iw / 3;
    let date = |value: &Option<String>| {
        value
            .as_deref()
            .map(|value| value.get(..10).unwrap_or(value).to_owned())
            .unwrap_or_else(|| "—".to_owned())
    };
    for (index, (label, value)) in [
        (
            "ui.store",
            slot.store.clone().unwrap_or_else(|| "—".to_owned()),
        ),
        ("ui.verified_on", date(&slot.checked_at)),
        ("ui.deal_ends", date(&slot.valid_until)),
    ]
    .into_iter()
    .enumerate()
    {
        let cx = ix + index as i32 * col_w;
        p.text(cx, cy, 18, label, 11.5, W::Reg, MUT);
        p.text_fit(
            cx,
            cy + 20,
            20,
            &value,
            13.0,
            W::Semi,
            if available { TXT } else { FAINT },
            col_w - 10,
        );
    }

    let cta_y = y + h - 26 - 48;
    let promotion_index = slot.store.as_ref().and_then(|store| {
        detail.promotions.iter().position(|promotion| {
            &promotion.store == store
                && Some(promotion.current_price_minor) == slot.current_minor
                && promotion.currency == slot.currency
        })
    });
    // When a verified price is selected, the CTA must open that same
    // store. Falling back to the first URL could send users to a different
    // retailer than the price displayed in the card.
    let store_action =
        store_action_index(&detail.stores, slot.store.as_deref()).map(Action::OpenCatalogStore);
    let (label, action) = match (promotion_index, store_action) {
        (Some(index), _) => (
            "ui.view_offer_in_store",
            Some(Action::OpenCatalogDetailPromotion(index)),
        ),
        (None, Some(action)) => ("ui.find_game_in_store", Some(action)),
        (None, None) => (
            product_store_cta_label(!detail.stores.is_empty(), false),
            None,
        ),
    };
    if action.is_some() {
        button(
            p,
            ix,
            cta_y,
            Some(iw),
            label,
            Some(Icon::Bag),
            Btn::Primary,
            PANEL,
            action,
        );
    } else {
        button_disabled(p, ix, cta_y, label, Some(Icon::Bag));
    }
    h
}

/// « Comparer les boutiques »: one row per store, each with its price slot.
/// Returns the panel height.
fn compare_stores_panel(
    p: &mut Painter,
    x: i32,
    y: i32,
    w: i32,
    detail: &IpcCatalogGameDetail,
    locale: usize,
    preferences: PricePreferences<'_>,
) -> i32 {
    // Promotions whose store has no listing still deserve a row.
    let orphan_promotions: Vec<usize> = detail
        .promotions
        .iter()
        .enumerate()
        .filter(|(_, promotion)| {
            !detail
                .stores
                .iter()
                .any(|store| store.store.eq_ignore_ascii_case(&promotion.store))
        })
        .map(|(index, _)| index)
        .take(64)
        .collect();
    // Only stores where the game is actually offered: an official listing URL
    // or a verified price. Identity-only entries (no listing) are hidden.
    let selling_stores: Vec<usize> = detail
        .stores
        .iter()
        .enumerate()
        .filter(|(_, store)| {
            store_has_valid_product_identity(store)
                || detail
                    .promotions
                    .iter()
                    .any(|promotion| promotion.store.eq_ignore_ascii_case(&store.store))
                || detail
                    .prices
                    .iter()
                    .any(|price| price.store.eq_ignore_ascii_case(&store.store))
        })
        .map(|(index, _)| index)
        .take(64)
        .collect();
    let store_rows = selling_stores.len();
    let rows = store_rows + orphan_promotions.len();
    let row_h = 58;
    let h = 92 + rows.max(1) as i32 * row_h;
    panel(p, x, y, w, h, 18);
    p.text(x + 22, y + 18, 24, "ui.compare_stores", 17.0, W::Semi, TXT);
    p.text_fit(
        x + 22,
        y + 46,
        18,
        "ui.official_stores_listing_this_game",
        11.5,
        W::Reg,
        MUT,
        w - 44,
    );
    if rows == 0 {
        p.text(
            x + 22,
            y + 82,
            20,
            "ui.no_official_store_lists_this",
            12.5,
            W::Reg,
            MUT,
        );
        return h;
    }
    let price_w = 120;
    for row in 0..rows {
        let ry = y + 78 + row as i32 * row_h;
        if row > 0 {
            p.fill(x + 18, ry - 4, w - 36, 1, LINE);
        }
        let (name, store_key, action) = if row < store_rows {
            let store_index = selling_stores[row];
            let store = &detail.stores[store_index];
            (
                store
                    .name
                    .clone()
                    .filter(|name| !name.trim().is_empty())
                    .unwrap_or_else(|| store_display_name(&store.store)),
                store.store.clone(),
                store
                    .url
                    .as_ref()
                    .map(|_| Action::OpenCatalogStore(store_index)),
            )
        } else {
            let index = orphan_promotions[row - store_rows];
            let promotion = &detail.promotions[index];
            (
                store_display_name(&promotion.store),
                promotion.store.clone(),
                Some(Action::OpenCatalogDetailPromotion(index)),
            )
        };
        let slot = crate::prices::store_price_with_regional(
            detail.amethys_id,
            &detail.prices,
            &store_key,
            &detail.promotions,
            preferences.currency,
            preferences.country,
            locale,
        );
        p.rrect(x + 20, ry + 8, 34, 34, 9, PANEL_HI);
        p.icon(Icon::Bag, x + 29, ry + 17, 16, MUT, PANEL_HI);
        let name_w = w - 20 - 34 - 14 - price_w - 60;
        p.text_fit(x + 68, ry + 4, 22, &name, 13.5, W::Semi, TXT, name_w);
        let mut sub = match (slot.discount_percent(), slot.region_country.is_some()) {
            (Some(percent), true) => crate::locale::tf(
                "ui.verified_regional_sale",
                &[("percent", &(percent).to_string())],
            ),
            (Some(percent), false) => crate::locale::tf(
                "ui.verified_sale_non_regional",
                &[("percent", &(percent).to_string())],
            ),
            (None, _) if slot.is_free() => "ui.free_on_this_store".to_owned(),
            (None, true) if slot.is_available() => "ui.verified_price".to_owned(),
            (None, false) if slot.is_available() => "ui.verified_price_non_regional".to_owned(),
            (None, _) => "ui.price_coming_soon".to_owned(),
        };
        if slot.simulated {
            sub = crate::locale::tf("ui.simulation_prices", &[("detail", &sub)]);
        }
        p.text_fit(
            x + 68,
            ry + 26,
            18,
            &sub,
            11.0,
            W::Reg,
            if slot.discount_percent().is_some() {
                GREEN
            } else {
                MUT
            },
            name_w,
        );
        let price = price_label(&slot, locale);
        p.text_right(
            x + w - 50,
            ry + 4,
            44,
            &price,
            15.0,
            W::Semi,
            if slot.is_available() { TXT } else { FAINT },
        );
        if let Some(action) = action {
            p.icon(Icon::Search, x + w - 38, ry + 18, 14, VIO_HI, PANEL);
            p.hit_with(x + 12, ry, w - 24, row_h - 8, 8, action, false, Hover::Soft);
        }
    }
    h
}

pub fn store_product(
    p: &mut Painter,
    lay: &Layout,
    detail: Option<&IpcCatalogGameDetail>,
    loading: bool,
    error: Option<&str>,
    locale: usize,
    preferences: PricePreferences<'_>,
) -> i32 {
    backdrop(p, lay);
    let (mx, mw) = (lay.mx, lay.mw);
    let Some(detail) = detail else {
        button(
            p,
            mx,
            24,
            None,
            "ui.back_to_store",
            Some(Icon::Back),
            Btn::Secondary,
            PANEL,
            Some(Action::BackToStore),
        );
        let y = 88;
        panel(p, mx, y, mw, 150, 18);
        let (title, body) = if loading {
            (
                "ui.loading_product_page",
                "ui.retrieving_catalogue_information",
            )
        } else {
            (
                "ui.product_page_unavailable",
                error.unwrap_or("ui.unable_to_retrieve_this_game"),
            )
        };
        p.text(mx + 22, y + 22, 26, title, 19.0, W::Semi, TXT);
        p.paragraph(mx + 22, y + 62, mw - 44, 20, body, 13.0, W::Reg, MUT, 3);
        return y + 180;
    };

    let compact = lay.compact();
    let id = detail.amethys_id.to_string();

    // Blurred banner behind the game: the cover art, softened and darkened.
    let banner_y = 16;
    let banner_h = if compact { 300 } else { 340 };
    p.blurred_cover_banner(&id, "", &detail.name, mx, banner_y, mw, banner_h);
    p.gradient(
        mx,
        banner_y,
        mw,
        banner_h,
        180.0,
        &[
            (0.0, Color::rgba(10, 8, 16, 70)),
            (0.55, Color::rgba(10, 8, 16, 150)),
            (1.0, Color::rgba(11, 10, 17, 255)),
        ],
    );
    p.round_corners(mx, banner_y, mw, banner_h, 22, BG);
    button(
        p,
        mx + 18,
        banner_y + 18,
        None,
        "ui.store",
        Some(Icon::Back),
        Btn::Secondary,
        PANEL,
        Some(Action::BackToStore),
    );

    let cover_w = if compact { 120 } else { 168 };
    let cover_h = cover_w * 4 / 3;
    let cover_x = mx + 26;
    let cover_y = banner_y + banner_h - cover_h - 26;
    p.shadow(cover_x, cover_y, cover_w, cover_h, 14, 12, 90);
    p.cover_or_placeholder(&id, "", &detail.name, cover_x, cover_y, cover_w, cover_h);
    p.round_corners(cover_x, cover_y, cover_w, cover_h, 14, BG);
    p.rrect_line(
        cover_x,
        cover_y,
        cover_w,
        cover_h,
        14,
        alpha(Color::WHITE, 42),
    );

    let info_x = cover_x + cover_w + 26;
    let info_w = (mx + mw - 26 - info_x).max(120);
    let title_lines = 2;
    let title_size = if compact { 26.0 } else { 36.0 };
    let title_lh = if compact { 32 } else { 44 };
    let title_h = p.paragraph_height(
        info_w,
        title_lh,
        &detail.name,
        title_size,
        W::Disp,
        title_lines,
    );
    let meta: Vec<&str> = [
        detail.developer.as_deref(),
        detail.publisher.as_deref(),
        detail.release_date.as_deref(),
    ]
    .into_iter()
    .flatten()
    .filter(|value| !value.trim().is_empty())
    .collect();
    let block_h = title_h + 26 + if detail.genres.is_empty() { 0 } else { 30 };
    let mut ty = cover_y + cover_h - block_h;
    p.paragraph(
        info_x,
        ty,
        info_w,
        title_lh,
        &detail.name,
        title_size,
        W::Disp,
        Color::WHITE,
        title_lines,
    );
    ty += title_h + 4;
    let meta_line = if meta.is_empty() {
        "ui.publication_information_not_provided".to_owned()
    } else {
        meta.join(" · ")
    };
    p.text_fit(info_x, ty, 20, &meta_line, 13.0, W::Med, SOFT, info_w);
    ty += 28;
    let mut gx = info_x;
    for genre in detail.genres.iter().take(4) {
        let gw = p.width(genre, 11.5, W::Med).round() as i32 + 22;
        if gx + gw > info_x + info_w {
            break;
        }
        p.rrect_line(gx, ty, gw, 24, 12, alpha(Color::WHITE, 50));
        p.text_center(gx, gw, ty, 24, genre, 11.5, W::Med, SOFT);
        gx += gw + 8;
    }

    // Two columns: description + store comparison on the left half, the
    // large best-price card on the right half. Stacked on narrow windows.
    let mut y = banner_y + banner_h + 24;
    let two_columns = mw >= 900;
    let gap = 24;
    let col_w = if two_columns { (mw - gap) / 2 } else { mw };
    let right_x = if two_columns { mx + col_w + gap } else { mx };

    let mut right_bottom = y;
    if two_columns {
        right_bottom = y + best_price_card(p, right_x, y, col_w, detail, locale, preferences);
    } else {
        y += best_price_card(p, mx, y, mw, detail, locale, preferences) + 18;
    }

    let mut left_y = y;
    if let Some(summary) = detail
        .summary
        .as_deref()
        .filter(|summary| !summary.trim().is_empty())
    {
        let max_lines = if two_columns { 8 } else { 12 };
        let desc_h =
            (p.paragraph_height(col_w - 48, 22, summary, 13.5, W::Reg, max_lines) + 70).max(120);
        panel(p, mx, left_y, col_w, desc_h, 18);
        p.text(mx + 24, left_y + 18, 24, "ui.about", 17.0, W::Semi, TXT);
        p.paragraph(
            mx + 24,
            left_y + 52,
            col_w - 48,
            22,
            summary,
            13.5,
            W::Reg,
            SOFT,
            max_lines,
        );
        left_y += desc_h + 18;
    }
    left_y += compare_stores_panel(p, mx, left_y, col_w, detail, locale, preferences) + 18;

    left_y.max(right_bottom + 18)
}

// ---------------------------------------------------------------- settings
/// Widest the settings content column gets, so controls stay close to labels.
const SETTINGS_CONTENT_MAX_W: i32 = 860;
const SETTINGS_NAV_W: i32 = 212;
const SETTINGS_NAV_STEP: i32 = 44;

struct SettingsCategory {
    title: &'static str,
    nav_label: &'static str,
    description: &'static str,
    icon: Icon,
}

const SETTINGS_CATEGORIES: [SettingsCategory; 4] = [
    SettingsCategory {
        title: "ui.general",
        nav_label: "ui.general",
        description: "ui.startup_notifications_updates",
        icon: Icon::Sliders,
    },
    SettingsCategory {
        title: "ui.appearance_and_language",
        nav_label: "ui.appearance_and_language",
        description: "ui.colour_language_currency",
        icon: Icon::Contrast,
    },
    SettingsCategory {
        title: "ui.games_library",
        nav_label: "ui.games_library_2",
        description: "ui.local_library",
        icon: Icon::Library,
    },
    SettingsCategory {
        title: "account.mon_compte",
        nav_label: "account.mon_compte",
        description: "account.parametres_de_ton_compte",
        icon: Icon::Gem,
    },
];

/// Number of settings categories, used to clamp the selected one.
pub const SETTINGS_CATEGORY_COUNT: usize = SETTINGS_CATEGORIES.len();

fn settings_category_index(index: usize) -> usize {
    index.min(SETTINGS_CATEGORY_COUNT - 1)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountStage {
    Login,
    Register,
    RegisterPassword,
    VerifyEmail,
    ChooseUsername,
    SetupPasskey,
    SetupTotp,
    ConfirmTotp,
    LoginTotp,
    /// Sign-in with a one-time recovery code instead of the authenticator.
    LoginRecovery,
    /// One-time display of the freshly generated recovery codes.
    RecoveryCodes,
    ForgotPassword,
    ResetPassword,
    SignedIn,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountField {
    Email,
    Password,
    PasswordConfirm,
    Proof,
    Code,
    SocialHandle,
    SocialBio,
    FriendHandle,
}
pub const ACCOUNT_USERNAME_SUGGESTIONS: [&str; 8] = [
    "LunarFox",
    "NovaByte",
    "PixelRider",
    "SilverWolf",
    "NeonFalcon",
    "EchoStorm",
    "FrostPixel",
    "QuietComet",
];

pub struct AccountView<'a> {
    pub stage: AccountStage,
    pub email: &'a str,
    pub remember_me: bool,
    pub password: &'a str,
    pub confirmation: &'a str,
    pub proof: &'a str,
    pub code: &'a str,
    pub password_visible: bool,
    pub password_present: bool,
    pub proof_present: bool,
    pub focused: Option<AccountField>,
    pub totp_uri: Option<&'a str>,
    pub onboarding_available: bool,
    pub status: Option<&'a str>,
    pub error: Option<&'a str>,
    pub loading: bool,
    pub factors: &'a [(String, String)],
    pub passkeys: &'a [crate::account_client::PasskeyFactor],
    pub selected_factor: usize,
    pub sessions: &'a [crate::account_client::SessionSummary],
    pub social_profile: Option<&'a crate::account_client::SocialProfile>,
    pub social_handle: &'a str,
    pub social_bio: &'a str,
    pub friend_handle: &'a str,
    pub friends: &'a [crate::account_client::FriendSummary],
    pub friend_requests: &'a [crate::account_client::FriendRequestSummary],
    pub profile_visibility: &'a str,
    pub activity_visibility: &'a str,
    pub show_presence: bool,
    pub show_game_activity: bool,
    pub mfa_fresh: bool,
    /// The pending sign-in offers a passkey challenge.
    pub passkey_available: bool,
    /// The pending sign-in offers a recovery-code challenge.
    pub recovery_available: bool,
    pub recovery_codes: &'a [String],
}
pub struct SettingsView {
    pub selected_category: usize,
    pub library_sort: usize,
    pub startup_page: usize,
    pub close_after_launch: bool,
    pub keep_agent_running_on_close: bool,
    pub confirm_before_remove: bool,
    pub notifications_enabled: bool,
    pub accent_color: u32,
    pub accent_hex: String,
    pub accent_hex_focused: bool,
    pub custom_colors: [u32; 8],
    pub custom_color_count: usize,
    pub language_locale: usize,
    pub currency_index: usize,
    pub language_menu_open: bool,
    pub currency_menu_open: bool,
    pub update_status: String,
    pub update_version: Option<String>,
    pub update_busy: bool,
    pub update_available: bool,
    pub update_downloaded: bool,
}

/// The control shown by one working preference.
enum SettingControl {
    Switch(bool, Action),
    Choice([(&'static str, Action); 2], usize),
    AccentPicker(u32, String, bool, [u32; 8], usize),
    LanguageSelect(usize, bool),
    CurrencySelect(usize, bool),
}

struct SettingRow {
    title: &'static str,
    description: &'static str,
    control: SettingControl,
}

/// Working preferences of a category. Categories without any return nothing.
fn setting_rows(category: usize, view: &SettingsView) -> Vec<SettingRow> {
    match category {
        0 => vec![
            SettingRow {
                title: "ui.startup_page",
                description: "ui.page_shown_at_startup",
                control: SettingControl::Choice(
                    [
                        ("account.library", Action::SetStartupPage(0)),
                        ("ui.store", Action::SetStartupPage(1)),
                    ],
                    view.startup_page,
                ),
            },
            SettingRow {
                title: "ui.after_launching_a_game",
                description: "ui.automatically_close_amethys_when_the",
                control: SettingControl::Switch(
                    view.close_after_launch,
                    Action::ToggleCloseAfterLaunch,
                ),
            },
            SettingRow {
                title: "ui.keep_amethys_core_running_after",
                description: "ui.when_disabled_amethys_agent_exe",
                control: SettingControl::Switch(
                    view.keep_agent_running_on_close,
                    Action::ToggleKeepAgentRunningOnClose,
                ),
            },
            SettingRow {
                title: "ui.launcher_notifications",
                description: "ui.show_confirmations_errors_are_always",
                control: SettingControl::Switch(
                    view.notifications_enabled,
                    Action::ToggleNotifications,
                ),
            },
        ],
        1 => vec![
            SettingRow {
                title: "ui.accent_colour",
                description: "ui.palette_or_custom_colour",
                control: SettingControl::AccentPicker(
                    view.accent_color,
                    view.accent_hex.clone(),
                    view.accent_hex_focused,
                    view.custom_colors,
                    view.custom_color_count,
                ),
            },
            SettingRow {
                title: "ui.interface_language",
                description: "ui.language_of_menus_and_text",
                control: SettingControl::LanguageSelect(
                    view.language_locale,
                    view.language_menu_open,
                ),
            },
            SettingRow {
                title: "ui.price_currency",
                description: "ui.prices_shown_in_this_currency",
                control: SettingControl::CurrencySelect(
                    view.currency_index,
                    view.currency_menu_open,
                ),
            },
        ],
        2 => vec![
            SettingRow {
                title: "ui.default_sorting",
                description: "ui.order_used_in_the_library",
                control: SettingControl::Choice(
                    [
                        ("ui.name", Action::SetLibrarySort(0)),
                        ("ui.platform", Action::SetLibrarySort(1)),
                    ],
                    view.library_sort,
                ),
            },
            SettingRow {
                title: "ui.confirm_before_removal",
                description: "ui.ask_for_confirmation_before_removing",
                control: SettingControl::Switch(
                    view.confirm_before_remove,
                    Action::ToggleConfirmBeforeRemove,
                ),
            },
        ],
        _ => Vec::new(),
    }
}

const LOCALE_SELECT_W: i32 = 300;
const LOCALE_OPTION_H: i32 = 40;

fn option_list_height(count: usize, open: bool) -> i32 {
    if open {
        count as i32 * LOCALE_OPTION_H + 16
    } else {
        0
    }
}
fn option_select_box(
    p: &mut Painter,
    x: i32,
    y: i32,
    w: i32,
    label: &str,
    open: bool,
    action: Action,
) {
    p.rrect(x, y, w, 40, 12, SIDE);
    p.rrect_line(
        x,
        y,
        w,
        40,
        12,
        if open { VIO } else { alpha(Color::WHITE, 22) },
    );
    p.text_fit(x + 14, y, 40, label, 13.0, W::Semi, TXT, w - 48);
    let (cx, cy) = ((x + w - 22) as f32, (y + 20) as f32);
    let points = if open {
        [(cx - 5.0, cy + 3.0), (cx + 5.0, cy + 3.0), (cx, cy - 3.0)]
    } else {
        [(cx - 5.0, cy - 3.0), (cx + 5.0, cy - 3.0), (cx, cy + 3.0)]
    };
    p.poly(&points, MUT);
    p.hit_with(x, y, w, 40, 12, action, false, Hover::Glow);
}
fn language_select_list(p: &mut Painter, x: i32, y: i32, w: i32, selected: usize) {
    let options = crate::locale::language_options();
    p.rrect(
        x,
        y,
        w,
        option_list_height(options.len(), true) - 8,
        12,
        SIDE,
    );
    p.rrect_line(
        x,
        y,
        w,
        option_list_height(options.len(), true) - 8,
        12,
        alpha(Color::WHITE, 22),
    );
    for (n, (locale_index, label)) in options.into_iter().enumerate() {
        let oy = y + 4 + n as i32 * LOCALE_OPTION_H;
        let on = locale_index == selected;
        if on {
            p.rrect(x + 4, oy, w - 8, LOCALE_OPTION_H - 4, 9, ACT);
        }
        p.text_fit(
            x + 16,
            oy,
            LOCALE_OPTION_H - 4,
            &label,
            13.0,
            if on { W::Semi } else { W::Med },
            if on { TXT } else { SOFT },
            w - 60,
        );
        if on {
            p.icon(Icon::Check, x + w - 34, oy + 10, 16, VIO_HI, ACT);
        }
        p.hit_with(
            x + 4,
            oy,
            w - 8,
            LOCALE_OPTION_H - 4,
            9,
            Action::SetLanguage(locale_index),
            false,
            Hover::Soft,
        );
    }
}
/// Currency choices are shown as a compact grid so the list stays short.
const CURRENCY_CELL_W: i32 = 124;
const CURRENCY_CELL_H: i32 = 36;

/// Columns, popup width and popup height for the currency grid.
fn currency_grid(avail_w: i32) -> (i32, i32, i32) {
    let count = crate::locale::currency_options().len() as i32;
    let cols = ((avail_w - 8) / CURRENCY_CELL_W)
        .clamp(1, 5)
        .min(count.max(1));
    let rows = (count + cols - 1) / cols;
    (cols, cols * CURRENCY_CELL_W + 8, rows * CURRENCY_CELL_H + 8)
}

fn currency_select_list(p: &mut Painter, x: i32, y: i32, avail_w: i32, selected: usize) {
    let options = crate::locale::currency_options();
    let (cols, w, h) = currency_grid(avail_w);
    p.rrect(x, y, w, h, 12, SIDE);
    p.rrect_line(x, y, w, h, 12, alpha(Color::WHITE, 22));
    for (index, currency) in options.iter().enumerate() {
        let cx = x + 4 + (index as i32 % cols) * CURRENCY_CELL_W;
        let cy = y + 4 + (index as i32 / cols) * CURRENCY_CELL_H;
        let on = index == selected;
        if on {
            p.rrect(cx, cy, CURRENCY_CELL_W, CURRENCY_CELL_H, 9, ACT);
        }
        p.text_fit(
            cx + 12,
            cy,
            CURRENCY_CELL_H,
            &crate::locale::currency_display(currency),
            12.5,
            if on { W::Semi } else { W::Med },
            if on { TXT } else { SOFT },
            CURRENCY_CELL_W - 20,
        );
        p.hit_with(
            cx,
            cy,
            CURRENCY_CELL_W,
            CURRENCY_CELL_H,
            9,
            Action::SetCurrency(index),
            false,
            Hover::Soft,
        );
    }
}

fn settings_nav_item(p: &mut Painter, x: i32, y: i32, w: i32, index: usize, selected: bool) {
    let category = &SETTINGS_CATEGORIES[index];
    let bg = if selected { ACT } else { PANEL };
    if selected {
        p.rrect(x, y, w, 40, 10, ACT);
    }
    p.icon(
        category.icon,
        x + 12,
        y + 11,
        18,
        if selected { VIO_HI } else { MUT },
        bg,
    );
    p.text_fit(
        x + 42,
        y,
        40,
        category.nav_label,
        13.0,
        if selected { W::Semi } else { W::Med },
        if selected { TXT } else { MUT },
        w - 50,
    );
    p.hit_with(
        x,
        y,
        w,
        40,
        10,
        Action::SelectSettingsCategory(index),
        false,
        Hover::Soft,
    );
}

/// On/off switch, 44x24.
fn switch_control(p: &mut Painter, x: i32, y: i32, on: bool, action: Action) {
    if on {
        p.rrect(x, y, 44, 24, 12, VIO);
        p.circle(x + 32, y + 12, 8, VIO_DARK);
    } else {
        p.rrect(x, y, 44, 24, 12, LINE);
        p.rrect_line(x, y, 44, 24, 12, alpha(Color::WHITE, 40));
        p.circle(x + 12, y + 12, 8, MUT);
    }
    p.hit_with(x, y, 44, 24, 12, action, false, Hover::Glow);
}

/// Two-option segmented selector, 40 high.
fn choice_control(
    p: &mut Painter,
    x: i32,
    y: i32,
    w: i32,
    options: [(&str, Action); 2],
    active: usize,
) {
    p.rrect(x, y, w, 40, 12, SIDE);
    p.rrect_line(x, y, w, 40, 12, alpha(Color::WHITE, 22));
    let segment = (w - 12) / 2;
    for (index, (label, action)) in options.into_iter().enumerate() {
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
        p.text_center(
            sx,
            segment,
            y + 4,
            32,
            label,
            12.5,
            W::Semi,
            if on { VIO_DARK } else { MUT },
        );
        p.hit_with(sx, y + 4, segment, 32, 9, action, false, Hover::Soft);
    }
}

/// Small uppercase heading above a settings card.
fn settings_heading(p: &mut Painter, x: i32, y: i32, label: &str) -> i32 {
    p.text(x + 4, y, 18, label, 10.5, W::Semi, FAINT);
    26
}

fn row_separator(p: &mut Painter, x: i32, y: i32, w: i32) {
    p.fill(x + 1, y, w - 2, 1, alpha(Color::WHITE, 13));
}

/// Convert RGB24 into HSV (hue degrees, saturation/value in 0..1).
pub(crate) fn rgb_to_hsv(rgb: u32) -> (f32, f32, f32) {
    let r = ((rgb >> 16) & 255) as f32 / 255.0;
    let g = ((rgb >> 8) & 255) as f32 / 255.0;
    let b = (rgb & 255) as f32 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d <= f32::EPSILON {
        0.0
    } else if max == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    (
        h.rem_euclid(360.0),
        if max <= f32::EPSILON { 0.0 } else { d / max },
        max,
    )
}
fn color_from_rgb(rgb: u32) -> Color {
    Color::rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}
/// Convert HSV into RGB24.
pub(crate) fn hsv_to_rgb(hue: f32, saturation: f32, value: f32) -> u32 {
    let h = hue.rem_euclid(360.0) / 60.0;
    let s = saturation.clamp(0.0, 1.0);
    let v = value.clamp(0.0, 1.0);
    let c = v * s;
    let x = c * (1.0 - (h.rem_euclid(2.0) - 1.0).abs());
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    let byte = |n: f32| ((n + m) * 255.0).round().clamp(0.0, 255.0) as u32;
    (byte(r) << 16) | (byte(g) << 8) | byte(b)
}

// ------------------------------------------------------------ accent picker
/// Ready-made accent colours offered before the free colour picker.
const ACCENT_PRESETS: [u32; 10] = [
    0xB59BFF, 0x8C9EFF, 0x5FA8FF, 0x4FD1E0, 0x52DDA6, 0xA8E063, 0xF5BA5C, 0xFF8A6B, 0xFF7EB6,
    0xE070E8,
];
const PRESET_SIZE: i32 = 28;
const PRESET_STEP: i32 = 38;
const PICKER_PLANE_H: i32 = 140;

fn accent_preset_columns(w: i32) -> i32 {
    ((w - 36 + 10) / PRESET_STEP).clamp(1, ACCENT_PRESETS.len() as i32)
}

fn accent_preset_block_h(w: i32) -> i32 {
    let rows =
        (ACCENT_PRESETS.len() as i32 + accent_preset_columns(w) - 1) / accent_preset_columns(w);
    22 + rows * PRESET_STEP
}

fn accent_row_height(w: i32) -> i32 {
    let top = 72 + accent_preset_block_h(w) + 14;
    if w >= 680 {
        top + 22 + PICKER_PLANE_H + 12 + 14 + 26
    } else {
        // plane, hue strip, hex field, save button and the saved colours below.
        top + 22 + PICKER_PLANE_H + 12 + 14 + 22 + 40 + 44 + 24 + 2 * 30 + 26
    }
}

fn color_swatch(
    p: &mut Painter,
    x: i32,
    y: i32,
    size: i32,
    rgb: u32,
    active: bool,
    action: Action,
) {
    p.rrect(x, y, size, size, 8, color_from_rgb(rgb));
    p.rrect_line(x, y, size, size, 8, alpha(Color::WHITE, 60));
    if active {
        p.rrect_line(x - 3, y - 3, size + 6, size + 6, 10, Color::WHITE);
    }
    p.hit_with(x, y, size, size, 8, action, false, Hover::Glow);
}

#[allow(clippy::too_many_arguments)]
fn accent_picker(
    p: &mut Painter,
    x: i32,
    ry: i32,
    w: i32,
    active: u32,
    value: &str,
    focused: bool,
    custom_colors: &[u32; 8],
    custom_count: usize,
) {
    let (hue, saturation, brightness) = rgb_to_hsv(active);
    let wide = w >= 680;
    let px = x + 18;
    let mut y = ry + 72;

    // Presets.
    p.text(px, y, 16, "ui.preset_colours", 9.5, W::Semi, FAINT);
    let cols = accent_preset_columns(w);
    for (i, rgb) in ACCENT_PRESETS.iter().copied().enumerate() {
        let sx = px + 3 + (i as i32 % cols) * PRESET_STEP;
        let sy = y + 24 + (i as i32 / cols) * PRESET_STEP;
        color_swatch(
            p,
            sx,
            sy,
            PRESET_SIZE,
            rgb,
            rgb == active,
            Action::SetAccentColor(rgb),
        );
    }
    y += accent_preset_block_h(w) + 14;

    // Free colour picker.
    p.text(px, y, 16, "ui.custom_colour", 9.5, W::Semi, FAINT);
    y += 22;
    let plane_w = if wide {
        (w - 36 - 28 - 330).clamp(220, 400)
    } else {
        (w - 36).max(1)
    };
    p.rrect(
        px,
        y,
        plane_w,
        PICKER_PLANE_H,
        10,
        color_from_rgb(hsv_to_rgb(hue, 1.0, 1.0)),
    );
    p.gradient(
        px,
        y,
        plane_w,
        PICKER_PLANE_H,
        90.0,
        &[(0.0, Color::WHITE), (1.0, Color::rgba(255, 255, 255, 0))],
    );
    p.gradient(
        px,
        y,
        plane_w,
        PICKER_PLANE_H,
        180.0,
        &[(0.0, Color::rgba(0, 0, 0, 0)), (1.0, Color::BLACK)],
    );
    // Gradients are rectangular: restore the card surface in the four corners.
    p.round_corners(px, y, plane_w, PICKER_PLANE_H, 12, PANEL);
    p.rrect_line(px, y, plane_w, PICKER_PLANE_H, 12, alpha(Color::WHITE, 70));
    let mx = px + (saturation * (plane_w - 1) as f32).round() as i32;
    let my = y + ((1.0 - brightness) * (PICKER_PLANE_H - 1) as f32).round() as i32;
    p.circle(mx, my, 8, Color::BLACK);
    p.circle(mx, my, 6, Color::WHITE);
    p.hit_with(
        px,
        y,
        plane_w,
        PICKER_PLANE_H,
        10,
        Action::AccentSvPicker,
        false,
        Hover::Soft,
    );

    let hy = y + PICKER_PLANE_H + 12;
    let hue_stops = [
        (0.0, color_from_rgb(hsv_to_rgb(0.0, 1.0, 1.0))),
        (0.1667, color_from_rgb(hsv_to_rgb(60.0, 1.0, 1.0))),
        (0.3333, color_from_rgb(hsv_to_rgb(120.0, 1.0, 1.0))),
        (0.5, color_from_rgb(hsv_to_rgb(180.0, 1.0, 1.0))),
        (0.6667, color_from_rgb(hsv_to_rgb(240.0, 1.0, 1.0))),
        (0.8333, color_from_rgb(hsv_to_rgb(300.0, 1.0, 1.0))),
        (1.0, color_from_rgb(hsv_to_rgb(360.0, 1.0, 1.0))),
    ];
    p.gradient(px, hy, plane_w, 14, 90.0, &hue_stops);
    p.round_corners(px, hy, plane_w, 14, 7, PANEL);
    p.rrect_line(px, hy, plane_w, 14, 7, alpha(Color::WHITE, 110));
    let hm = px + (hue / 360.0 * (plane_w - 1) as f32).round() as i32;
    p.rrect(hm - 3, hy - 3, 6, 20, 2, Color::WHITE);
    p.hit_with(
        px,
        hy - 2,
        plane_w,
        18,
        8,
        Action::AccentHuePicker,
        false,
        Hover::Soft,
    );

    // Hex field, save button and saved colours.
    let (cx, mut cy) = if wide {
        (px + plane_w + 28, y)
    } else {
        (px, hy + 34)
    };
    let field_w = 150;
    p.rrect(cx, cy, field_w, 36, 10, PANEL_HI);
    p.rrect_line(
        cx,
        cy,
        field_w,
        36,
        10,
        if focused {
            VIO
        } else {
            alpha(Color::WHITE, 28)
        },
    );
    p.rrect(cx + 8, cy + 8, 20, 20, 6, color_from_rgb(active));
    p.text(
        cx + 38,
        cy,
        36,
        &format!("#{}", value.trim_start_matches('#')),
        12.5,
        W::Semi,
        TXT,
    );
    p.hit_with(
        cx,
        cy,
        field_w,
        36,
        10,
        Action::FocusAccentHex,
        false,
        Hover::Soft,
    );
    let (sx, sy) = (cx + field_w + 8, cy);
    p.rrect(sx, sy, 124, 36, 10, ACT);
    p.text_center(sx, 124, sy, 36, "ui.save", 12.0, W::Semi, VIO_HI);
    p.hit_with(
        sx,
        sy,
        124,
        36,
        10,
        Action::SaveAccentColor,
        false,
        Hover::Glow,
    );

    cy += 52;
    p.text(cx, cy, 16, "ui.saved_colours", 9.5, W::Semi, FAINT);
    for (index, color) in custom_colors.iter().copied().enumerate() {
        let col = if wide { 4 } else { 8 };
        let ox = cx + (index as i32 % col) * 36;
        let oy = cy + 24 + (index as i32 / col) * 36;
        if index < custom_count.min(8) {
            color_swatch(
                p,
                ox,
                oy,
                28,
                color,
                color == active,
                Action::SetAccentColor(color),
            );
        } else {
            p.rrect_line(ox, oy, 28, 28, 8, alpha(Color::WHITE, 35));
        }
    }
}

/// All working preferences of a category in a single card. Returns its height.
fn settings_card(
    p: &mut Painter,
    x: i32,
    y: i32,
    w: i32,
    view_h: i32,
    rows: Vec<SettingRow>,
) -> i32 {
    // On narrow cards the control moves under the text.
    let stacked = w < 560;
    let heights: Vec<i32> = rows
        .iter()
        .map(|row| match (stacked, &row.control) {
            (_, SettingControl::AccentPicker(..)) => accent_row_height(w),
            (false, SettingControl::LanguageSelect(..)) => 76,
            (true, SettingControl::LanguageSelect(..)) => 140,
            (false, SettingControl::CurrencySelect(..)) => 76,
            (true, SettingControl::CurrencySelect(..)) => 140,
            (false, _) => 76,
            (true, SettingControl::Switch(..)) => 124,
            (true, SettingControl::Choice(..)) => 140,
        })
        .collect();
    let total: i32 = heights.iter().sum();
    panel(p, x, y, w, total, 16);
    let mut ry = y;
    // Open drop-down lists float above the rows below them instead of
    // growing the card; they are drawn last so they are also hit first.
    let mut overlay: Option<(i32, i32, i32, bool, usize)> = None;
    for (index, (row, h)) in rows.into_iter().zip(heights).enumerate() {
        if index > 0 {
            row_separator(p, x, ry, w);
        }
        let control_w = match row.control {
            SettingControl::Switch(..) => 44,
            SettingControl::Choice(..) => 252.min(w - 36),
            SettingControl::AccentPicker(..) => 164.min(w - 36),
            SettingControl::LanguageSelect(..) | SettingControl::CurrencySelect(..) => {
                LOCALE_SELECT_W.min(w - 36)
            }
        };
        if stacked {
            p.text_fit(x + 18, ry + 12, 22, row.title, 14.0, W::Semi, TXT, w - 36);
            p.paragraph(
                x + 18,
                ry + 38,
                w - 36,
                18,
                row.description,
                11.5,
                W::Reg,
                MUT,
                2,
            );
        } else {
            let text_w = w - control_w - 60;
            p.text_fit(x + 20, ry + 17, 22, row.title, 14.0, W::Semi, TXT, text_w);
            p.text_fit(
                x + 20,
                ry + 42,
                18,
                row.description,
                12.0,
                W::Reg,
                MUT,
                text_w,
            );
        }
        match row.control {
            SettingControl::Switch(on, action) => {
                let (cx, cy) = if stacked {
                    (x + 18, ry + h - 36)
                } else {
                    (x + w - 20 - control_w, ry + 26)
                };
                switch_control(p, cx, cy, on, action);
            }
            SettingControl::AccentPicker(active, value, focused, custom_colors, custom_count) => {
                accent_picker(
                    p,
                    x,
                    ry,
                    w,
                    active,
                    &value,
                    focused,
                    &custom_colors,
                    custom_count,
                );
            }
            SettingControl::Choice(options, active) => {
                let (cx, cy) = if stacked {
                    (x + 18, ry + h - 54)
                } else {
                    (x + w - 20 - control_w, ry + 18)
                };
                choice_control(p, cx, cy, control_w, options, active);
            }
            SettingControl::LanguageSelect(selected, open) => {
                let (cx, cy) = if stacked {
                    (x + 18, ry + 86)
                } else {
                    (x + w - 20 - control_w, ry + 18)
                };
                let label = crate::locale::language_options()
                    .into_iter()
                    .find(|(index, _)| *index == selected)
                    .map(|(_, label)| label)
                    .unwrap_or_else(|| "ui.francais".to_owned());
                option_select_box(
                    p,
                    cx,
                    cy,
                    control_w,
                    &label,
                    open,
                    Action::ToggleLanguageMenu,
                );
                if open {
                    overlay = Some((cx, cy, control_w, true, selected));
                }
            }
            SettingControl::CurrencySelect(selected, open) => {
                let (cx, cy) = if stacked {
                    (x + 18, ry + 86)
                } else {
                    (x + w - 20 - control_w, ry + 18)
                };
                let currency = crate::locale::currency_options()
                    .get(selected)
                    .cloned()
                    .unwrap_or_else(|| "EUR".to_owned());
                option_select_box(
                    p,
                    cx,
                    cy,
                    control_w,
                    &crate::locale::currency_display(&currency),
                    open,
                    Action::ToggleCurrencyMenu,
                );
                if open {
                    overlay = Some((cx, cy, control_w, false, selected));
                }
            }
        }
        ry += h;
    }
    let mut bottom = total;
    if let Some((box_x, box_y, box_w, is_language, selected)) = overlay {
        let (list_x, list_w, list_h) = if is_language {
            let count = crate::locale::language_options().len();
            (box_x, box_w, option_list_height(count, true) - 8)
        } else {
            // Right-aligned with the select box, growing to the left.
            let avail = (box_x + box_w) - (x + 18);
            let (_, gw, gh) = currency_grid(avail);
            (box_x + box_w - gw, gw, gh)
        };
        // Open upward when the list would leave the window at the bottom.
        let below = box_y + 48;
        let above = box_y - 8 - list_h;
        let list_y = if below + list_h > view_h - 16 && above >= y {
            above
        } else {
            below
        };
        p.shadow(list_x, list_y, list_w, list_h, 12, 16, 120);
        if is_language {
            language_select_list(p, list_x, list_y, list_w, selected);
        } else {
            currency_select_list(p, list_x, list_y, list_w, selected);
        }
        bottom = bottom.max(list_y + list_h - y + 12);
    }
    bottom
}

/// Version and update controls: identity on the left, actions on the right
/// (stacked underneath on narrow windows). Returns the card height.
fn update_card(p: &mut Painter, x: i32, y: i32, w: i32, view: &SettingsView) -> i32 {
    let version = crate::locale::tf("ui.amethys_launcher", &[("n1", env!("CARGO_PKG_VERSION"))]);
    let mut buttons: Vec<(&str, Option<Icon>, Btn, Action)> = Vec::new();
    if !view.update_busy {
        if view.update_available {
            buttons.push((
                "ui.notes_de_version",
                None,
                Btn::Secondary,
                Action::OpenUpdateNotes,
            ));
        }
        buttons.push((
            "ui.check_for_updates",
            Some(Icon::Refresh),
            Btn::Secondary,
            Action::CheckForUpdates,
        ));
        if view.update_available && !view.update_downloaded {
            buttons.push(("ui.telecharger", None, Btn::Primary, Action::DownloadUpdate));
        } else if view.update_downloaded {
            buttons.push(("ui.installer", None, Btn::Primary, Action::InstallUpdate));
        }
    }
    let widths: Vec<i32> = buttons
        .iter()
        .map(|(label, icon, _, _)| button_width(p, label, *icon))
        .collect();
    let buttons_w: i32 = widths.iter().sum::<i32>() + 10 * (widths.len() as i32 - 1).max(0);
    let busy_w = p.width("ui.operation_en_cours", 12.5, W::Semi).round() as i32;
    let actions_w = if view.update_busy { busy_w } else { buttons_w };
    let inline = w >= 560 && actions_w + 84 + 220 <= w - 20;
    let has_version = view.update_version.is_some();
    let text_w = if inline {
        w - 84 - actions_w - 40
    } else {
        w - 104
    };
    let status_h = p.paragraph_height(text_w, 18, &view.update_status, 12.5, W::Reg, 2);
    let info_h = (46 + status_h + if has_version { 26 } else { 0 } + 20).max(88);
    let h = if inline { info_h } else { info_h + 56 };

    panel(p, x, y, w, h, 16);
    let ink = if view.update_available { AMBER } else { GREEN };
    let ink_bg = if view.update_available {
        AMBER_DARK
    } else {
        GREEN_DARK
    };
    icon_badge(
        p,
        x + 20,
        y + 20,
        48,
        if view.update_available {
            Icon::Alert
        } else {
            Icon::Check
        },
        ink,
        ink_bg,
    );
    let text_w = if inline {
        w - 84 - actions_w - 40
    } else {
        w - 104
    };
    p.text_fit(x + 84, y + 20, 24, &version, 15.0, W::Semi, TXT, text_w);
    p.paragraph(
        x + 84,
        y + 46,
        text_w,
        18,
        &view.update_status,
        12.5,
        W::Reg,
        MUT,
        2,
    );
    if let Some(v) = &view.update_version {
        p.text_fit(
            x + 84,
            y + 46 + status_h + 6,
            20,
            &crate::locale::tf("ui.disponible", &[("v", &(v).to_string())]),
            12.0,
            W::Semi,
            VIO_HI,
            text_w,
        );
    }

    if view.update_busy {
        let (bx, by) = if inline {
            (x + w - 20 - busy_w, y + (h - 24) / 2)
        } else {
            (x + 20, y + h - 40)
        };
        p.text(bx, by, 24, "ui.operation_en_cours", 12.5, W::Semi, VIO_HI);
    } else if inline {
        let mut bx = x + w - 20 - buttons_w;
        let by = y + (h - BTN_H) / 2;
        for ((label, icon, kind, action), bw) in buttons.into_iter().zip(widths) {
            button(p, bx, by, Some(bw), label, icon, kind, PANEL, Some(action));
            bx += bw + 10;
        }
    } else {
        let mut bx = x + 20;
        let by = y + h - 56;
        let avail = w - 40;
        let n = buttons.len().max(1) as i32;
        let bw = (avail - 10 * (n - 1)) / n;
        for (label, icon, kind, action) in buttons {
            button(p, bx, by, Some(bw), label, icon, kind, PANEL, Some(action));
            bx += bw + 10;
        }
    }
    h
}

#[allow(clippy::too_many_arguments)] // Explicit field geometry keeps the GhostEngine painter API simple.
fn account_input(
    p: &mut Painter,
    x: i32,
    y: i32,
    w: i32,
    label: &str,
    value: &str,
    placeholder: &str,
    focused: bool,
    action: Action,
) -> i32 {
    p.text(x, y, 18, label, 11.5, W::Semi, SOFT);
    p.rrect(x, y + 22, w, 44, 12, PANEL_HI);
    p.rrect_line(x, y + 22, w, 44, 12, if focused { VIO } else { LINE });
    let shown = if value.is_empty() { placeholder } else { value };
    p.text_fit(
        x + 14,
        y + 34,
        22,
        shown,
        13.0,
        W::Reg,
        if value.is_empty() { FAINT } else { TXT },
        w - 28,
    );
    p.hit(x, y + 22, w, 44, 12, action, false);
    78
}

#[allow(clippy::too_many_arguments)]
fn account_password_input(
    p: &mut Painter,
    x: i32,
    y: i32,
    w: i32,
    label: &str,
    value: &str,
    placeholder: &str,
    focused: bool,
    action: Action,
    visible: bool,
) -> i32 {
    let input_w = (w - 82).max(120);
    account_input(p, x, y, input_w, label, value, placeholder, focused, action);
    button(
        p,
        x + input_w + 8,
        y + 24,
        Some((w - input_w - 8).max(66)),
        if visible { "ui.masquer" } else { "ui.afficher" },
        None,
        Btn::Secondary,
        PANEL_HI,
        Some(Action::AccountTogglePasswordVisibility),
    );
    78
}

#[allow(clippy::too_many_arguments)] // Explicit button geometry mirrors the shared painter helpers.
fn account_button(
    p: &mut Painter,
    x: i32,
    y: i32,
    w: i32,
    label: &str,
    action: Action,
    primary: bool,
    enabled: bool,
) -> i32 {
    let background = if primary { VIO } else { PANEL_HI };
    let foreground = if primary { VIO_DARK } else { SOFT };
    p.rrect(x, y, w, 42, 12, if enabled { background } else { PANEL });
    p.rrect_line(x, y, w, 42, 12, if enabled { alpha(VIO, 90) } else { LINE });
    p.text_center(
        x,
        w,
        y + 10,
        22,
        label,
        12.5,
        W::Semi,
        if enabled { foreground } else { FAINT },
    );
    if enabled {
        p.hit(x, y, w, 42, 12, action, false);
    }
    54
}

#[allow(unused_assignments)] // The last `cy +=` of each stage is read when measuring.
fn account_settings_content(
    p: &mut Painter,
    x: i32,
    y: i32,
    w: i32,
    view: &AccountView<'_>,
    forced_height: Option<i32>,
) -> (i32, i32) {
    let card_w = w.min(match view.stage {
        AccountStage::SignedIn => 620,
        AccountStage::RecoveryCodes => 560,
        AccountStage::ChooseUsername => 500,
        AccountStage::SetupPasskey => 520,
        AccountStage::SetupTotp => 520,
        _ => 500,
    });
    let x = x + ((w - card_w).max(0) / 2);
    let mut cy = y;
    let visible_sessions = view.sessions.len().min(5);
    let panel_height = forced_height.unwrap_or(if view.stage == AccountStage::SignedIn {
        1050 + visible_sessions as i32 * 52
            + view.passkeys.len() as i32 * 48
            + if view.factors.len() > 1 {
                view.factors.len() as i32 * 42 + 24
            } else {
                0
            }
    } else {
        520
    });
    panel(p, x, cy, card_w, panel_height, 24);
    let inner_x = x + 24;
    let inner_w = card_w - 48;
    cy += 24;
    let (heading, subtitle) = match view.stage {
        AccountStage::Login => ("account.sign_in", "ui.connecte_toi_a_ton_compte_amethys"),
        AccountStage::Register => (
            "account.creer_un_compte",
            "ui.commence_par_renseigner_ton_adresse_e",
        ),
        AccountStage::RegisterPassword => (
            "ui.choisir_un_mot_de_passe",
            "ui.password_12_to_128_characters",
        ),
        AccountStage::VerifyEmail => ("ui.verifier_ton_adresse_e_mail", "ui.6_digit_code_sent_by"),
        AccountStage::ChooseUsername => ("ui.choisir_ton_pseudo", "ui.public_username"),
        AccountStage::SetupPasskey => (
            "ui.creer_ta_premiere_passkey",
            "ui.utilise_windows_hello_touch_id_ton",
        ),
        AccountStage::SetupTotp => (
            "ui.configurer_la_double_authentification",
            "ui.ajoute_amethys_a_ton_application_d",
        ),
        AccountStage::ConfirmTotp => (
            "ui.confirmer_l_authentificateur",
            "ui.6_digit_code_from_your",
        ),
        AccountStage::LoginTotp => {
            if view.factors.is_empty() && view.passkey_available {
                (
                    "ui.connexion_par_passkey",
                    "ui.valide_ta_passkey_dans_ton_navigateur",
                )
            } else {
                (
                    "ui.verification_en_deux_etapes",
                    "ui.saisis_le_code_de_ton_application",
                )
            }
        }
        AccountStage::LoginRecovery => ("ui.code_de_secours", "ui.recovery_code_single_use"),
        AccountStage::RecoveryCodes => (
            "ui.tes_codes_de_secours",
            "ui.enregistre_les_maintenant_ils_ne_seront",
        ),
        AccountStage::ForgotPassword => (
            "ui.mot_de_passe_oublie",
            "ui.si_un_compte_existe_pour_cette",
        ),
        AccountStage::ResetPassword => ("ui.nouveau_mot_de_passe", "ui.colle_le_lien_recu_par_e"),
        AccountStage::SignedIn => ("ui.compte_connecte", "ui.ta_session_est_active_sur_cet"),
    };
    let password_mask = "•".repeat(view.password.chars().count());
    let confirmation_mask = "•".repeat(view.confirmation.chars().count());
    let proof_mask = "•".repeat(view.proof.chars().count());
    let code_mask = "•".repeat(view.code.chars().count());
    p.text_fit(inner_x, cy, 30, heading, 21.0, W::Semi, TXT, inner_w);
    cy += 34;
    p.paragraph(inner_x, cy, inner_w, 18, subtitle, 12.0, W::Reg, MUT, 2);
    cy += 58;
    match view.stage {
        AccountStage::Login | AccountStage::Register | AccountStage::RegisterPassword => {
            if matches!(view.stage, AccountStage::Login | AccountStage::Register) {
                cy += account_input(
                    p,
                    inner_x,
                    cy,
                    inner_w,
                    "ui.adresse_e_mail",
                    view.email,
                    "nom@exemple.fr",
                    view.focused == Some(AccountField::Email),
                    Action::FocusAccountEmail,
                );
            }
            if matches!(
                view.stage,
                AccountStage::Login | AccountStage::RegisterPassword
            ) {
                cy += account_password_input(
                    p,
                    inner_x,
                    cy,
                    inner_w,
                    "ui.mot_de_passe",
                    if view.password.is_empty() {
                        ""
                    } else if view.password_visible {
                        view.password
                    } else {
                        &password_mask
                    },
                    "ui.ton_mot_de_passe",
                    view.focused == Some(AccountField::Password),
                    Action::FocusAccountPassword,
                    view.password_visible,
                );
            }
            if view.stage == AccountStage::RegisterPassword {
                cy += account_password_input(
                    p,
                    inner_x,
                    cy,
                    inner_w,
                    "ui.confirme_ton_mot_de_passe",
                    if view.confirmation.is_empty() {
                        ""
                    } else if view.password_visible {
                        view.confirmation
                    } else {
                        &confirmation_mask
                    },
                    "ui.repete_ton_mot_de_passe",
                    view.focused == Some(AccountField::PasswordConfirm),
                    Action::FocusAccountPasswordConfirm,
                    view.password_visible,
                );
            }
            if view.stage == AccountStage::Login {
                p.rrect(
                    inner_x,
                    cy + 2,
                    16,
                    16,
                    4,
                    if view.remember_me { VIO } else { PANEL_HI },
                );
                p.rrect_line(inner_x, cy + 2, 16, 16, 4, LINE);
                if view.remember_me {
                    p.text(inner_x + 3, cy + 2, 14, "✓", 10.0, W::Semi, VIO_DARK);
                }
                p.text(
                    inner_x + 26,
                    cy + 2,
                    18,
                    "ui.rester_connecte_sur_cet_appareil",
                    10.5,
                    W::Med,
                    SOFT,
                );
                p.text(
                    inner_x + 26,
                    cy + 19,
                    16,
                    "ui.jeton_stocke_dans_le_coffre_fort",
                    9.0,
                    W::Reg,
                    MUT,
                );
                p.hit(
                    inner_x,
                    cy,
                    inner_w,
                    38,
                    6,
                    Action::AccountToggleRemember,
                    false,
                );
                cy += 42;
            }
            if view.stage == AccountStage::Login {
                cy += account_button(
                    p,
                    inner_x,
                    cy,
                    inner_w,
                    "app.se_connecter",
                    Action::AccountSubmitLogin,
                    true,
                    !view.loading,
                );
                cy += account_button(
                    p,
                    inner_x,
                    cy,
                    inner_w,
                    "account.creer_un_compte",
                    Action::AccountSwitchRegistration,
                    false,
                    !view.loading,
                );
                cy += account_button(
                    p,
                    inner_x,
                    cy,
                    inner_w,
                    "ui.mot_de_passe_oublie_2",
                    Action::AccountForgotPassword,
                    false,
                    !view.loading,
                );
            } else if view.stage == AccountStage::Register {
                cy += account_button(
                    p,
                    inner_x,
                    cy,
                    inner_w,
                    "ui.continuer",
                    Action::AccountContinueRegistration,
                    true,
                    !view.loading,
                );
                cy += account_button(
                    p,
                    inner_x,
                    cy,
                    inner_w,
                    "ui.j_ai_deja_un_compte",
                    Action::AccountSwitchLogin,
                    false,
                    !view.loading,
                );
            } else {
                cy += account_button(
                    p,
                    inner_x,
                    cy,
                    inner_w,
                    "ui.creer_mon_compte",
                    Action::AccountSubmitRegistration,
                    true,
                    !view.loading,
                );
                cy += account_button(
                    p,
                    inner_x,
                    cy,
                    inner_w,
                    "ui.retour_a_l_e_mail",
                    Action::AccountSwitchRegistration,
                    false,
                    !view.loading,
                );
            }
        }
        AccountStage::VerifyEmail => {
            p.text_fit(
                inner_x,
                cy,
                36,
                "ui.verifie_ta_boite_de_reception",
                13.0,
                W::Semi,
                SOFT,
                inner_w,
            );
            cy += 48;
            cy += account_input(
                p,
                inner_x,
                cy,
                inner_w,
                "ui.code_de_verification",
                if view.proof.is_empty() {
                    ""
                } else {
                    &proof_mask
                },
                "000000",
                view.focused == Some(AccountField::Proof),
                Action::FocusAccountProof,
            );
            cy += account_button(
                p,
                inner_x,
                cy,
                inner_w,
                "ui.verifier_mon_adresse",
                Action::AccountVerifyEmail,
                true,
                !view.loading,
            );
            cy += account_button(
                p,
                inner_x,
                cy,
                inner_w,
                "ui.renvoyer_l_e_mail",
                Action::AccountResendVerification,
                false,
                !view.loading,
            );
        }
        AccountStage::ChooseUsername => {
            cy += account_input(
                p,
                inner_x,
                cy,
                inner_w,
                "PSEUDO",
                view.social_handle,
                "ui.ex_lunarfox",
                view.focused == Some(AccountField::SocialHandle),
                Action::FocusSocialHandle,
            );
            p.text_fit(
                inner_x,
                cy,
                20,
                &crate::locale::tf("ui.identifiant_public", &[("n1", &view.social_handle)]),
                11.5,
                W::Semi,
                VIO_HI,
                inner_w,
            );
            cy += 26;
            p.text(
                inner_x,
                cy,
                18,
                "ui.ou_choisis_une_suggestion",
                10.5,
                W::Semi,
                SOFT,
            );
            cy += 24;
            let gap = 8;
            let cell_w = (inner_w - gap) / 2;
            for (index, suggestion) in ACCOUNT_USERNAME_SUGGESTIONS.iter().enumerate() {
                let column = (index % 2) as i32;
                let row = (index / 2) as i32;
                let sx = inner_x + column * (cell_w + gap);
                let sy = cy + row * 38;
                let selected = view.social_handle.eq_ignore_ascii_case(suggestion);
                p.rrect(sx, sy, cell_w, 32, 9, if selected { ACT } else { PANEL_HI });
                p.rrect_line(sx, sy, cell_w, 32, 9, if selected { VIO } else { LINE });
                p.text_fit(
                    sx + 10,
                    sy,
                    32,
                    suggestion,
                    11.5,
                    W::Semi,
                    if selected { VIO_HI } else { SOFT },
                    cell_w - 20,
                );
                p.hit(
                    sx,
                    sy,
                    cell_w,
                    32,
                    9,
                    Action::AccountPickUsername(index),
                    false,
                );
            }
            cy += 4 * 38 + 12;
            cy += account_button(
                p,
                inner_x,
                cy,
                inner_w,
                "ui.continuer",
                Action::AccountContinueUsername,
                true,
                !view.loading,
            );
        }
        AccountStage::SetupPasskey => {
            if view.onboarding_available {
                p.paragraph(
                    inner_x,
                    cy,
                    inner_w,
                    18,
                    "ui.ton_adresse_e_mail_est_verifiee",
                    11.5,
                    W::Reg,
                    SOFT,
                    3,
                );
                cy += 76;
                cy += account_button(
                    p,
                    inner_x,
                    cy,
                    inner_w,
                    "ui.creer_ma_premiere_passkey",
                    Action::AccountBeginPasskey,
                    true,
                    !view.loading,
                );
            } else {
                p.paragraph(
                    inner_x,
                    cy,
                    inner_w,
                    18,
                    "ui.le_jeton_d_activation_a_expire",
                    11.5,
                    W::Reg,
                    SOFT,
                    3,
                );
                cy += 72;
                cy += account_password_input(
                    p,
                    inner_x,
                    cy,
                    inner_w,
                    "ui.mot_de_passe_du_compte",
                    if view.password.is_empty() {
                        ""
                    } else if view.password_visible {
                        view.password
                    } else {
                        &password_mask
                    },
                    "ui.ton_mot_de_passe",
                    view.focused == Some(AccountField::Password),
                    Action::FocusAccountPassword,
                    view.password_visible,
                );
                cy += account_button(
                    p,
                    inner_x,
                    cy,
                    inner_w,
                    "ui.reprendre_l_activation_par_passkey",
                    Action::AccountRecoverTotp,
                    true,
                    !view.loading && view.password_present,
                );
            }
        }
        AccountStage::SetupTotp => {
            if let Some(uri) = view.totp_uri.filter(|_| view.onboarding_available) {
                p.text_fit(
                    inner_x,
                    cy,
                    24,
                    "ui.scanne_ce_qr_code_avec_ton",
                    11.5,
                    W::Semi,
                    SOFT,
                    inner_w,
                );
                cy += 30;
                let qr_size = 168;
                let qr_x = inner_x + (inner_w - qr_size) / 2;
                let qr_y = cy;
                match qrcode::QrCode::new(uri.as_bytes()) {
                    Ok(code) => {
                        let width = code.width();
                        let quiet = 4usize;
                        let module = (qr_size as usize / (width + quiet * 2)).max(1) as i32;
                        let rendered = module * (width as i32 + quiet as i32 * 2);
                        let origin_x = qr_x + (qr_size - rendered) / 2;
                        let origin_y = qr_y + (qr_size - rendered) / 2;
                        p.fill(qr_x, qr_y, qr_size, qr_size, Color::WHITE);
                        let colors = code.to_colors();
                        for row in 0..width {
                            for column in 0..width {
                                if colors[row * width + column] == qrcode::Color::Dark {
                                    p.fill(
                                        origin_x + (column as i32 + quiet as i32) * module,
                                        origin_y + (row as i32 + quiet as i32) * module,
                                        module,
                                        module,
                                        Color::BLACK,
                                    );
                                }
                            }
                        }
                    }
                    Err(_) => {
                        p.paragraph(
                            inner_x,
                            qr_y + 24,
                            inner_w,
                            18,
                            "ui.impossible_de_generer_le_qr_code",
                            10.5,
                            W::Reg,
                            AMBER,
                            3,
                        );
                    }
                }
                cy += qr_size + 8;
                cy += account_button(
                    p,
                    inner_x,
                    cy,
                    inner_w,
                    "ui.copier_l_uri_de_configuration",
                    Action::AccountCopyTotpUri,
                    false,
                    !view.loading,
                );
                p.text_fit(
                    inner_x,
                    cy + 2,
                    36,
                    "ui.garde_cette_cle_privee_ne_la",
                    10.5,
                    W::Semi,
                    AMBER,
                    inner_w,
                );
                cy += 38;
                cy += account_button(
                    p,
                    inner_x,
                    cy,
                    inner_w,
                    "ui.j_ai_ajoute_le_compte",
                    Action::AccountProceedTotpConfirm,
                    true,
                    !view.loading,
                );
            } else if view.onboarding_available {
                p.paragraph(
                    inner_x,
                    cy,
                    inner_w,
                    18,
                    "ui.email_verified_generate_the_totp",
                    12.0,
                    W::Reg,
                    SOFT,
                    3,
                );
                cy += 76;
                cy += account_button(
                    p,
                    inner_x,
                    cy,
                    inner_w,
                    "ui.generer_la_configuration_totp",
                    Action::AccountBeginTotp,
                    true,
                    !view.loading,
                );
            } else {
                p.paragraph(
                    inner_x,
                    cy,
                    inner_w,
                    18,
                    "ui.le_jeton_de_configuration_a_expire",
                    11.5,
                    W::Reg,
                    SOFT,
                    3,
                );
                cy += 72;
                cy += account_input(
                    p,
                    inner_x,
                    cy,
                    inner_w,
                    "ui.mot_de_passe_du_compte",
                    if view.password.is_empty() {
                        ""
                    } else if view.password_visible {
                        view.password
                    } else {
                        &password_mask
                    },
                    "ui.ton_mot_de_passe",
                    view.focused == Some(AccountField::Password),
                    Action::FocusAccountPassword,
                );
                cy += account_button(
                    p,
                    inner_x,
                    cy,
                    inner_w,
                    "ui.reprendre_la_configuration_totp",
                    Action::AccountRecoverTotp,
                    true,
                    !view.loading,
                );
            }
        }
        AccountStage::ConfirmTotp | AccountStage::LoginTotp => {
            if view.stage == AccountStage::LoginTotp && view.passkey_available {
                cy += account_button(
                    p,
                    inner_x,
                    cy,
                    inner_w,
                    "ui.se_connecter_avec_une_passkey",
                    Action::AccountUsePasskey,
                    true,
                    !view.loading,
                );
            }
            if view.stage == AccountStage::LoginTotp && !view.factors.is_empty() {
                p.text(inner_x, cy, 18, "AUTHENTIFICATEUR", 11.5, W::Semi, SOFT);
                cy += 24;
                for (index, (_, name)) in view.factors.iter().enumerate() {
                    let selected = index == view.selected_factor;
                    p.rrect(
                        inner_x,
                        cy,
                        inner_w,
                        36,
                        9,
                        if selected { ACT } else { PANEL_HI },
                    );
                    p.text_fit(
                        inner_x + 12,
                        cy + 9,
                        18,
                        name,
                        11.5,
                        W::Semi,
                        if selected { ACT_TXT } else { SOFT },
                        inner_w - 24,
                    );
                    p.hit(
                        inner_x,
                        cy,
                        inner_w,
                        36,
                        9,
                        Action::AccountSelectFactor(index),
                        false,
                    );
                    cy += 42;
                }
                cy += 8;
            }
            if view.stage == AccountStage::ConfirmTotp || !view.factors.is_empty() {
                cy += account_input(
                    p,
                    inner_x,
                    cy,
                    inner_w,
                    "ui.code_a_six_chiffres",
                    if view.code.is_empty() { "" } else { &code_mask },
                    "000000",
                    view.focused == Some(AccountField::Code),
                    Action::FocusAccountCode,
                );
                cy += account_button(
                    p,
                    inner_x,
                    cy,
                    inner_w,
                    if view.stage == AccountStage::LoginTotp {
                        "ui.valider_et_se_connecter"
                    } else {
                        "ui.activer_mon_compte"
                    },
                    if view.stage == AccountStage::LoginTotp {
                        Action::AccountSubmitTotpLogin
                    } else {
                        Action::AccountConfirmTotp
                    },
                    !view.passkey_available,
                    !view.loading,
                );
            }
            if view.stage == AccountStage::LoginTotp && view.recovery_available {
                cy += account_button(
                    p,
                    inner_x,
                    cy,
                    inner_w,
                    "ui.utiliser_un_code_de_secours",
                    Action::AccountUseRecoveryCode,
                    false,
                    !view.loading,
                );
            }
        }
        AccountStage::LoginRecovery => {
            cy += account_input(
                p,
                inner_x,
                cy,
                inner_w,
                "ui.code_de_secours_2",
                if view.code.is_empty() { "" } else { &code_mask },
                "ui.un_code_de_secours",
                view.focused == Some(AccountField::Code),
                Action::FocusAccountCode,
            );
            cy += account_button(
                p,
                inner_x,
                cy,
                inner_w,
                "ui.valider_et_se_connecter",
                Action::AccountSubmitRecoveryLogin,
                true,
                !view.loading,
            );
            if view.passkey_available {
                cy += account_button(
                    p,
                    inner_x,
                    cy,
                    inner_w,
                    "ui.se_connecter_avec_une_passkey",
                    Action::AccountUsePasskey,
                    false,
                    !view.loading,
                );
            }
            if !view.factors.is_empty() {
                cy += account_button(
                    p,
                    inner_x,
                    cy,
                    inner_w,
                    "ui.revenir_au_code_de_l_application",
                    Action::AccountBackToTotp,
                    false,
                    !view.loading,
                );
            }
        }
        AccountStage::RecoveryCodes => {
            let col_w = inner_w / 2;
            for (index, code) in view.recovery_codes.iter().enumerate() {
                let column = (index % 2) as i32;
                let row = (index / 2) as i32;
                p.text_fit(
                    inner_x + column * col_w,
                    cy + row * 26,
                    20,
                    code,
                    11.5,
                    W::Med,
                    TXT,
                    col_w - 8,
                );
            }
            cy += ((view.recovery_codes.len() as i32 + 1) / 2) * 26 + 16;
            cy += account_button(
                p,
                inner_x,
                cy,
                inner_w,
                "ui.copier_les_codes",
                Action::AccountCopyRecoveryCodes,
                false,
                !view.loading,
            );
            cy += account_button(
                p,
                inner_x,
                cy,
                inner_w,
                "ui.j_ai_sauvegarde_mes_codes",
                Action::AccountFinishRecoveryCodes,
                true,
                !view.loading,
            );
        }
        AccountStage::ForgotPassword => {
            cy += account_input(
                p,
                inner_x,
                cy,
                inner_w,
                "ui.adresse_e_mail",
                view.email,
                "nom@exemple.fr",
                view.focused == Some(AccountField::Email),
                Action::FocusAccountEmail,
            );
            cy += account_button(
                p,
                inner_x,
                cy,
                inner_w,
                "ui.envoyer_le_lien",
                Action::AccountSendReset,
                true,
                !view.loading,
            );
            cy += account_button(
                p,
                inner_x,
                cy,
                inner_w,
                "ui.retour_a_la_connexion",
                Action::AccountSwitchLogin,
                false,
                !view.loading,
            );
        }
        AccountStage::ResetPassword => {
            cy += account_input(
                p,
                inner_x,
                cy,
                inner_w,
                "ui.lien_ou_jeton_recu_par_e",
                if view.proof.is_empty() {
                    ""
                } else {
                    &proof_mask
                },
                "ui.colle_le_lien_recu_par_e_2",
                view.focused == Some(AccountField::Proof),
                Action::FocusAccountProof,
            );
            cy += account_input(
                p,
                inner_x,
                cy,
                inner_w,
                "ui.nouveau_mot_de_passe_2",
                if view.password.is_empty() {
                    ""
                } else if view.password_visible {
                    view.password
                } else {
                    &password_mask
                },
                "ui.12_a_128_caracteres",
                view.focused == Some(AccountField::Password),
                Action::FocusAccountPassword,
            );
            cy += account_button(
                p,
                inner_x,
                cy,
                inner_w,
                "ui.changer_le_mot_de_passe",
                Action::AccountConfirmReset,
                true,
                !view.loading,
            );
            cy += account_button(
                p,
                inner_x,
                cy,
                inner_w,
                "ui.retour_a_la_connexion",
                Action::AccountSwitchLogin,
                false,
                !view.loading,
            );
        }
        AccountStage::SignedIn => {
            p.rrect(inner_x, cy, inner_w, 64, 12, GREEN_DARK);
            p.text(
                inner_x + 16,
                cy + 12,
                18,
                "ui.session_authentifiee",
                13.0,
                W::Semi,
                GREEN,
            );
            p.text_fit(
                inner_x + 16,
                cy + 34,
                18,
                view.email,
                11.0,
                W::Reg,
                SOFT,
                inner_w - 32,
            );
            cy += 78;

            if let Some(profile) = view.social_profile {
                p.rrect(inner_x, cy, inner_w, 94, 12, PANEL_HI);
                p.text(
                    inner_x + 14,
                    cy + 10,
                    18,
                    "ui.profil_amethys",
                    10.5,
                    W::Semi,
                    ACT,
                );
                p.text_fit(
                    inner_x + 14,
                    cy + 31,
                    18,
                    &format!("@{}", profile.handle),
                    13.0,
                    W::Semi,
                    SOFT,
                    inner_w - 28,
                );
                p.paragraph(
                    inner_x + 14,
                    cy + 52,
                    inner_w - 28,
                    14,
                    &profile.bio,
                    10.0,
                    W::Reg,
                    MUT,
                    2,
                );
                cy += 106;
            } else {
                p.text(
                    inner_x,
                    cy,
                    18,
                    "ui.chargement_du_profil_amethys",
                    10.0,
                    W::Reg,
                    MUT,
                );
                cy += 24;
            }

            p.text(
                inner_x,
                cy,
                20,
                "ui.profil_social_amethys",
                12.5,
                W::Semi,
                SOFT,
            );
            cy += 26;
            cy += account_input(
                p,
                inner_x,
                cy,
                inner_w,
                "ui.pseudonyme_public",
                view.social_handle,
                "MonPseudo",
                view.focused == Some(AccountField::SocialHandle),
                Action::FocusSocialHandle,
            );
            cy += account_input(
                p,
                inner_x,
                cy,
                inner_w,
                "BIOGRAPHIE",
                view.social_bio,
                "ui.quelques_mots_sur_moi",
                view.focused == Some(AccountField::SocialBio),
                Action::FocusSocialBio,
            );
            let profile_visibility_next = match view.profile_visibility {
                "public" => 1,
                "friends" => 2,
                _ => 0,
            };
            let activity_visibility_next = match view.activity_visibility {
                "public" => 1,
                "friends" => 2,
                _ => 0,
            };
            cy += account_button(
                p,
                inner_x,
                cy,
                inner_w,
                &crate::locale::tf(
                    "ui.visibilite_du_profil",
                    &[("n1", &(view.profile_visibility).to_string())],
                ),
                Action::SetSocialProfileVisibility(profile_visibility_next),
                false,
                !view.loading,
            );
            cy += account_button(
                p,
                inner_x,
                cy,
                inner_w,
                &crate::locale::tf(
                    "ui.visibilite_de_l_activite",
                    &[("n1", &(view.activity_visibility).to_string())],
                ),
                Action::SetSocialActivityVisibility(activity_visibility_next),
                false,
                !view.loading,
            );
            cy += account_button(
                p,
                inner_x,
                cy,
                inner_w,
                if view.show_presence {
                    "ui.presence_visible_oui"
                } else {
                    "ui.presence_visible_non"
                },
                Action::ToggleSocialPresence,
                false,
                !view.loading,
            );
            cy += account_button(
                p,
                inner_x,
                cy,
                inner_w,
                if view.show_game_activity {
                    "ui.activite_de_jeu_visible_oui"
                } else {
                    "ui.activite_de_jeu_visible_non"
                },
                Action::ToggleSocialGameActivity,
                false,
                !view.loading,
            );
            cy += account_button(
                p,
                inner_x,
                cy,
                inner_w,
                "ui.enregistrer_le_profil",
                Action::AccountSaveSocialProfile,
                true,
                !view.loading,
            );
            cy += account_button(
                p,
                inner_x,
                cy,
                inner_w,
                "ui.importer_un_avatar_png_jpeg",
                Action::AccountUploadAvatar,
                false,
                !view.loading,
            );
            cy += account_button(
                p,
                inner_x,
                cy,
                inner_w,
                "ui.importer_une_banniere_png_jpeg",
                Action::AccountUploadBanner,
                false,
                !view.loading,
            );
            if view
                .social_profile
                .is_some_and(|profile| profile.avatar_asset_key.is_some())
            {
                cy += account_button(
                    p,
                    inner_x,
                    cy,
                    inner_w,
                    "ui.supprimer_lavatar",
                    Action::AccountDeleteAvatar,
                    false,
                    !view.loading,
                );
            }
            if view
                .social_profile
                .is_some_and(|profile| profile.banner_asset_key.is_some())
            {
                cy += account_button(
                    p,
                    inner_x,
                    cy,
                    inner_w,
                    "ui.supprimer_la_banniere",
                    Action::AccountDeleteBanner,
                    false,
                    !view.loading,
                );
            }

            p.text(inner_x, cy, 20, "AMIS", 12.5, W::Semi, SOFT);
            cy += 24;
            cy += account_input(
                p,
                inner_x,
                cy,
                inner_w,
                "ui.ajouter_un_ami",
                view.friend_handle,
                "ui.pseudonyme_amethys",
                view.focused == Some(AccountField::FriendHandle),
                Action::FocusFriendHandle,
            );
            cy += account_button(
                p,
                inner_x,
                cy,
                inner_w,
                "account.envoyer_une_demande_d_ami",
                Action::AccountRequestFriend,
                true,
                !view.loading,
            );
            cy += account_button(
                p,
                inner_x,
                cy,
                inner_w,
                "ui.voir_son_profil",
                Action::ViewTypedProfile,
                false,
                !view.loading,
            );
            p.text(
                inner_x,
                cy,
                18,
                &crate::locale::tf(
                    "ui.demandes_recues",
                    &[(
                        "n1",
                        &(view
                            .friend_requests
                            .iter()
                            .filter(|r| !r.requested_by_me)
                            .count())
                        .to_string(),
                    )],
                ),
                10.5,
                W::Semi,
                SOFT,
            );
            cy += 22;
            for (index, request) in view
                .friend_requests
                .iter()
                .filter(|r| !r.requested_by_me)
                .enumerate()
            {
                p.rrect(inner_x, cy, inner_w, 42, 8, PANEL_HI);
                p.text_fit(
                    inner_x + 9,
                    cy + 6,
                    18,
                    &format!("@{}", request.handle),
                    10.5,
                    W::Semi,
                    SOFT,
                    inner_w - 18,
                );
                p.hit(
                    inner_x,
                    cy,
                    inner_w,
                    42,
                    8,
                    Action::AccountAcceptFriendRequest(index),
                    false,
                );
                cy += 44;
                cy += account_button(
                    p,
                    inner_x,
                    cy,
                    inner_w,
                    "ui.accepter_la_demande",
                    Action::AccountAcceptFriendRequest(index),
                    false,
                    !view.loading,
                );
                cy += account_button(
                    p,
                    inner_x,
                    cy,
                    inner_w,
                    "ui.refuser_la_demande",
                    Action::AccountDeclineFriendRequest(index),
                    false,
                    !view.loading,
                );
            }
            p.text(
                inner_x,
                cy,
                18,
                &crate::locale::tf(
                    "ui.demandes_envoyees",
                    &[(
                        "n1",
                        &(view
                            .friend_requests
                            .iter()
                            .filter(|r| r.requested_by_me)
                            .count())
                        .to_string(),
                    )],
                ),
                10.5,
                W::Semi,
                SOFT,
            );
            cy += 22;
            for (index, request) in view
                .friend_requests
                .iter()
                .filter(|r| r.requested_by_me)
                .enumerate()
            {
                p.text(
                    inner_x + 8,
                    cy,
                    18,
                    &crate::locale::tf("ui.en_attente", &[("n1", &request.handle)]),
                    10.0,
                    W::Reg,
                    MUT,
                );
                cy += 20;
                cy += account_button(
                    p,
                    inner_x,
                    cy,
                    inner_w,
                    "ui.annuler_la_demande",
                    Action::AccountCancelFriendRequest(index),
                    false,
                    !view.loading,
                );
            }
            p.text(
                inner_x,
                cy,
                18,
                &crate::locale::tf(
                    "ui.liste_d_amis",
                    &[("n1", &(view.friends.len()).to_string())],
                ),
                10.5,
                W::Semi,
                SOFT,
            );
            cy += 22;
            for (index, friend) in view.friends.iter().enumerate().take(100) {
                p.rrect(inner_x, cy, inner_w, 38, 8, PANEL_HI);
                p.text_fit(
                    inner_x + 9,
                    cy + 10,
                    18,
                    &format!("@{}", friend.handle),
                    10.5,
                    W::Semi,
                    SOFT,
                    inner_w - 18,
                );
                cy += 40;
                cy += account_button(
                    p,
                    inner_x,
                    cy,
                    inner_w,
                    "ui.retirer_cet_ami",
                    Action::AccountRemoveFriend(index),
                    false,
                    !view.loading,
                );
                cy += account_button(
                    p,
                    inner_x,
                    cy,
                    inner_w,
                    "ui.bloquer",
                    Action::AccountBlockFriend(index),
                    false,
                    !view.loading,
                );
            }
            cy += 18;

            p.text(
                inner_x,
                cy,
                18,
                "ui.confirmer_ton_identite",
                11.0,
                W::Semi,
                SOFT,
            );
            cy += 24;
            if view.factors.len() > 1 {
                p.text(inner_x, cy, 18, "AUTHENTIFICATEUR", 10.5, W::Semi, SOFT);
                cy += 22;
                for (index, (_, name)) in view.factors.iter().enumerate() {
                    let selected = index == view.selected_factor;
                    p.rrect(
                        inner_x,
                        cy,
                        inner_w,
                        34,
                        8,
                        if selected { ACT } else { PANEL_HI },
                    );
                    p.text_fit(
                        inner_x + 10,
                        cy + 8,
                        18,
                        name,
                        10.5,
                        W::Semi,
                        if selected { ACT_TXT } else { SOFT },
                        inner_w - 20,
                    );
                    p.hit(
                        inner_x,
                        cy,
                        inner_w,
                        34,
                        8,
                        Action::AccountSelectFactor(index),
                        false,
                    );
                    cy += 40;
                }
                cy += 4;
            }
            cy += account_input(
                p,
                inner_x,
                cy,
                inner_w,
                "ui.code_totp_a_six_chiffres",
                if view.code.is_empty() { "" } else { &code_mask },
                "000000",
                view.focused == Some(AccountField::Code),
                Action::FocusAccountCode,
            );
            cy += account_button(
                p,
                inner_x,
                cy,
                inner_w,
                "ui.confirmer_le_code_mfa",
                Action::AccountReauthenticate,
                false,
                !view.loading,
            );
            p.text_fit(
                inner_x,
                cy,
                18,
                if view.mfa_fresh {
                    "ui.authentification_recente_gestion_des_sessions_autorisee"
                } else {
                    "ui.la_revocation_des_sessions_necessite_une"
                },
                10.5,
                W::Reg,
                if view.mfa_fresh { GREEN } else { MUT },
                inner_w,
            );
            cy += 28;

            p.text(
                inner_x,
                cy,
                20,
                "ui.changer_le_mot_de_passe_2",
                12.0,
                W::Semi,
                SOFT,
            );
            cy += 24;
            cy += account_input(
                p,
                inner_x,
                cy,
                inner_w,
                "ui.mot_de_passe_actuel",
                if view.password.is_empty() {
                    ""
                } else if view.password_visible {
                    view.password
                } else {
                    &password_mask
                },
                "ui.mot_de_passe_actuel_2",
                view.focused == Some(AccountField::Password),
                Action::FocusAccountPassword,
            );
            cy += account_input(
                p,
                inner_x,
                cy,
                inner_w,
                "ui.nouveau_mot_de_passe_2",
                if view.proof.is_empty() {
                    ""
                } else if view.password_visible {
                    view.proof
                } else {
                    &proof_mask
                },
                "ui.nouveau_mot_de_passe",
                view.focused == Some(AccountField::Proof),
                Action::FocusAccountProof,
            );
            cy += account_button(
                p,
                inner_x,
                cy,
                inner_w,
                "ui.enregistrer_le_nouveau_mot_de_passe",
                Action::AccountChangePassword,
                true,
                view.mfa_fresh && !view.loading && view.password_present && view.proof_present,
            );
            p.paragraph(
                inner_x,
                cy,
                inner_w,
                16,
                "ui.une_confirmation_totp_recente_est_obligatoire",
                10.0,
                W::Reg,
                MUT,
                2,
            );
            cy += 42;

            p.text(
                inner_x,
                cy,
                20,
                "ui.passkeys_et_cles_de_securite",
                12.0,
                W::Semi,
                SOFT,
            );
            cy += 24;
            p.paragraph(
                inner_x,
                cy,
                inner_w,
                16,
                "ui.plusieurs_passkeys_peuvent_etre_enregistrees_sur",
                9.5,
                W::Reg,
                MUT,
                2,
            );
            cy += 34;
            if view.passkeys.is_empty() {
                p.text(
                    inner_x,
                    cy,
                    18,
                    "ui.aucune_passkey_enregistree_ou_liste_indisponible",
                    10.0,
                    W::Reg,
                    MUT,
                );
                cy += 24;
            } else {
                for (index, passkey) in view.passkeys.iter().enumerate() {
                    p.rrect(inner_x, cy, inner_w, 38, 8, PANEL_HI);
                    p.text_fit(
                        inner_x + 10,
                        cy + 10,
                        18,
                        &passkey.display_name,
                        10.5,
                        W::Semi,
                        SOFT,
                        inner_w - 112,
                    );
                    let bx = inner_x + inner_w - 94;
                    p.rrect(
                        bx,
                        cy + 4,
                        86,
                        30,
                        7,
                        if view.mfa_fresh { RED_DARK } else { PANEL },
                    );
                    p.text_center(
                        bx,
                        86,
                        cy + 12,
                        14,
                        "ui.revoquer",
                        9.0,
                        W::Semi,
                        if view.mfa_fresh { RED } else { MUT },
                    );
                    if view.mfa_fresh && !view.loading {
                        p.hit(
                            bx,
                            cy + 4,
                            86,
                            30,
                            7,
                            Action::AccountRevokePasskey(index),
                            false,
                        );
                    }
                    cy += 44;
                }
            }
            cy += account_button(
                p,
                inner_x,
                cy,
                inner_w,
                "ui.ajouter_une_passkey",
                Action::AccountAddPasskey,
                true,
                view.mfa_fresh && !view.loading,
            );
            if !view.mfa_fresh {
                p.text_fit(
                    inner_x,
                    cy,
                    18,
                    "ui.reconnecte_toi_avec_un_facteur_mfa",
                    9.5,
                    W::Reg,
                    MUT,
                    inner_w,
                );
                cy += 22;
            }
            cy += 12;
            p.text(
                inner_x,
                cy,
                20,
                "ui.appareils_connectes",
                12.0,
                W::Semi,
                SOFT,
            );
            cy += 26;
            if view.sessions.is_empty() {
                p.text(
                    inner_x,
                    cy,
                    18,
                    "ui.chargement_des_sessions_ou_aucune_session",
                    10.5,
                    W::Reg,
                    MUT,
                );
                cy += 26;
            } else {
                for (index, session) in view.sessions.iter().take(5).enumerate() {
                    p.rrect(inner_x, cy, inner_w, 44, 9, PANEL_HI);
                    let device = session
                        .device_name
                        .as_deref()
                        .filter(|name| !name.is_empty())
                        .unwrap_or(if session.is_current {
                            "ui.cet_appareil"
                        } else {
                            "ui.autre_appareil"
                        });
                    p.text_fit(
                        inner_x + 10,
                        cy + 6,
                        16,
                        device,
                        10.5,
                        W::Semi,
                        SOFT,
                        inner_w - 118,
                    );
                    p.text(
                        inner_x + 10,
                        cy + 25,
                        14,
                        if session.is_current {
                            "ui.session_actuelle"
                        } else {
                            "ui.session_active"
                        },
                        9.0,
                        W::Reg,
                        MUT,
                    );
                    if !session.is_current {
                        let bx = inner_x + inner_w - 100;
                        p.rrect(
                            bx,
                            cy + 7,
                            90,
                            30,
                            7,
                            if view.mfa_fresh { RED_DARK } else { PANEL },
                        );
                        p.text_center(
                            bx,
                            90,
                            cy + 15,
                            14,
                            "ui.revoquer",
                            9.0,
                            W::Semi,
                            if view.mfa_fresh { RED } else { MUT },
                        );
                        if view.mfa_fresh && !view.loading {
                            p.hit(
                                bx,
                                cy + 7,
                                90,
                                30,
                                7,
                                Action::AccountRevokeSession(index),
                                false,
                            );
                        }
                    }
                    cy += 50;
                }
                if view.sessions.len() > visible_sessions {
                    p.text(
                        inner_x,
                        cy,
                        18,
                        "ui.la_liste_est_limitee_aux_cinq",
                        9.5,
                        W::Reg,
                        MUT,
                    );
                    cy += 20;
                }
            }
            cy += account_button(
                p,
                inner_x,
                cy,
                inner_w,
                "ui.revoquer_toutes_les_autres_sessions",
                Action::AccountRevokeOthers,
                false,
                view.mfa_fresh && !view.loading,
            );
            account_button(
                p,
                inner_x,
                cy,
                inner_w,
                "account.se_deconnecter",
                Action::AccountLogout,
                false,
                !view.loading,
            );
        }
    }
    let content_end = cy;
    // Keep feedback below the final control instead of pinning it to the
    // panel footer, where long friend/session lists could be painted over.
    let status_y = content_end + 10;
    if view.loading {
        p.text(
            inner_x,
            status_y,
            18,
            "ui.communication_avec_le_service_de_compte",
            10.5,
            W::Reg,
            MUT,
        );
    } else if let Some(error) = view.error {
        p.paragraph(inner_x, status_y, inner_w, 16, error, 10.5, W::Reg, RED, 2);
    } else if let Some(status) = view.status {
        p.paragraph(
            inner_x,
            status_y,
            inner_w,
            16,
            status,
            10.5,
            W::Reg,
            GREEN,
            2,
        );
    }
    (y + panel_height + 24, content_end)
}

/// Title, working preferences and footer. Returns the bottom edge.
fn settings_content(
    p: &mut Painter,
    x: i32,
    y: i32,
    w: i32,
    view_h: i32,
    view: &SettingsView,
) -> i32 {
    let selected = settings_category_index(view.selected_category);
    let category = &SETTINGS_CATEGORIES[selected];
    p.text_fit(x, y, 28, category.title, 21.0, W::Semi, TXT, w);
    p.paragraph(x, y + 32, w, 18, category.description, 12.5, W::Reg, MUT, 2);
    let mut cy = y + 76;

    let rows = setting_rows(selected, view);
    if !rows.is_empty() {
        cy += settings_heading(p, x, cy, "ui.preferences");
        cy += settings_card(p, x, cy, w, view_h, rows) + 20;
    }
    if selected == 0 {
        cy += settings_heading(p, x, cy, "ui.updates");
        cy += update_card(p, x, cy, w, view);
    }
    cy + 20
}

/// Full-window account screen: sign-in, sign-up, recovery and account management.
/// The card is sized to its content and centred, except the (long) signed-in view.
pub fn account_page(p: &mut Painter, lay: &Layout, view: &AccountView<'_>) -> i32 {
    let w = lay.w;
    let tint = p.accent_tint(42);
    let glow = p.accent_tint(40);
    p.gradient(
        0,
        0,
        w,
        640,
        180.0,
        &[(0.0, tint), (1.0, Color::rgba(11, 10, 17, 0))],
    );
    p.glow(w / 2, 0, 640, glow, 0, 0, w, 640);
    button(
        p,
        w - 16 - 120,
        22,
        Some(120),
        "ui.fermer",
        Some(Icon::Close),
        Btn::Secondary,
        BG,
        Some(Action::CloseAccountWindow),
    );
    let tall = view.stage == AccountStage::SignedIn;
    let (forced, card_h, y) = if tall {
        let (bottom, _) = account_settings_content(&mut p.scratch(), 0, 0, w, view, None);
        (None, bottom - 24, 72)
    } else {
        let (_, end) = account_settings_content(&mut p.scratch(), 0, 0, w, view, Some(2000));
        let message = if view.status.is_some() || view.error.is_some() {
            44
        } else {
            0
        };
        let card_h = end + 12 + message;
        (Some(card_h), card_h, ((lay.h - card_h) / 2).max(72))
    };
    account_settings_content(p, 0, y, w, view, forced);
    (y + card_h + 40).max(lay.h)
}

pub fn settings(
    p: &mut Painter,
    lay: &Layout,
    view: &SettingsView,
    account: &AccountView<'_>,
) -> i32 {
    backdrop(p, lay);
    let (mx, mw) = (lay.mx, lay.mw);
    let selected = settings_category_index(view.selected_category);

    p.text(mx, 28, 42, "ui.settings", 34.0, W::Disp, TXT);
    p.text_fit(
        mx,
        72,
        22,
        "ui.configure_amethys_to_your_preferences",
        13.5,
        W::Reg,
        MUT,
        mw,
    );

    let y = 116;
    if mw >= 760 {
        let nav_h = SETTINGS_CATEGORY_COUNT as i32 * SETTINGS_NAV_STEP + 12;
        panel(p, mx, y, SETTINGS_NAV_W, nav_h, 16);
        for index in 0..SETTINGS_CATEGORY_COUNT {
            settings_nav_item(
                p,
                mx + 8,
                y + 8 + index as i32 * SETTINGS_NAV_STEP,
                SETTINGS_NAV_W - 16,
                index,
                selected == index,
            );
        }
        let gap = 24;
        let content_x = mx + SETTINGS_NAV_W + gap;
        let content_w = (mw - SETTINGS_NAV_W - gap).min(SETTINGS_CONTENT_MAX_W);
        if selected == 3 {
            let (bottom, _) = account_settings_content(p, content_x, y, content_w, account, None);
            return bottom.max(y + nav_h + 20);
        }
        let bottom = settings_content(p, content_x, y, content_w, lay.h, view);
        return bottom.max(y + nav_h + 20);
    }

    // Compact layout: categories in a grid above the selected panel.
    let cols: usize = if mw >= 430 { 2 } else { 1 };
    let item_w = (mw - 16 - 8 * (cols as i32 - 1)) / cols as i32;
    let rows = SETTINGS_CATEGORY_COUNT.div_ceil(cols);
    let nav_h = rows as i32 * SETTINGS_NAV_STEP + 12;
    panel(p, mx, y, mw, nav_h, 16);
    for index in 0..SETTINGS_CATEGORY_COUNT {
        settings_nav_item(
            p,
            mx + 8 + (index % cols) as i32 * (item_w + 8),
            y + 8 + (index / cols) as i32 * SETTINGS_NAV_STEP,
            item_w,
            index,
            selected == index,
        );
    }
    if selected == 3 {
        let (bottom, _) = account_settings_content(
            p,
            mx,
            y + nav_h + GAP,
            mw.min(SETTINGS_CONTENT_MAX_W),
            account,
            None,
        );
        bottom
    } else {
        settings_content(
            p,
            mx,
            y + nav_h + GAP,
            mw.min(SETTINGS_CONTENT_MAX_W),
            lay.h,
            view,
        )
    }
}

// ------------------------------------------------------------------ dialog
/// Confirmation dialog for removing a library entry, drawn at the current
/// scroll offset so it always appears in the visible part of the window.
pub fn remove_secondary_location_dialog(
    p: &mut Painter,
    lay: &Layout,
    game_name: &str,
    path: &str,
    offset: i32,
) {
    p.fill(0, 0, lay.side_w, lay.h, Color::rgba(0, 0, 0, 150));
    p.fill(
        lay.side_w,
        offset,
        lay.w - lay.side_w,
        lay.h,
        Color::rgba(0, 0, 0, 150),
    );
    let mw = 500.min(lay.w - lay.side_w - 24);
    let mh = if lay.mw < 400 { 310 } else { 278 };
    let mx = lay.side_w + (lay.w - lay.side_w - mw) / 2;
    let my = offset + (lay.h - mh) / 2;
    p.shadow(mx, my, mw, mh, 20, 28, 160);
    p.rrect(mx, my, mw, mh, 20, Color::rgb(0x17, 0x14, 0x21));
    p.rrect_line(mx, my, mw, mh, 20, alpha(Color::WHITE, 34));
    icon_badge(p, mx + 24, my + 24, 44, Icon::Trash, RED, RED_DARK);
    p.text_fit(
        mx + 84,
        my + 24,
        24,
        "ui.remove_this_installation",
        17.0,
        W::Semi,
        TXT,
        mw - 108,
    );
    let name = p.ellipsize(game_name, 13.5, W::Med, mw - 108);
    p.text(mx + 84, my + 50, 20, &name, 13.5, W::Med, VIO_HI);
    p.paragraph(
        mx + 24,
        my + 88,
        mw - 48,
        20,
        "ui.only_this_secondary_location_will",
        13.0,
        W::Reg,
        MUT,
        4,
    );
    let shown_path = p.ellipsize_path(path, 11.5, W::Reg, mw - 48);
    p.text(mx + 24, my + 180, 18, &shown_path, 11.5, W::Reg, SOFT);
    let dialog_bg = Color::rgb(0x17, 0x14, 0x21);
    if mw < 400 {
        let bw = mw - 48;
        let cancel_y = my + mh - 24 - BTN_H;
        let confirm_y = cancel_y - BTN_H - 8;
        button(
            p,
            mx + 24,
            confirm_y,
            Some(bw),
            "ui.remove",
            Some(Icon::Trash),
            Btn::Danger,
            dialog_bg,
            None,
        );
        button(
            p,
            mx + 24,
            cancel_y,
            Some(bw),
            "ui.cancel",
            None,
            Btn::Ghost,
            dialog_bg,
            None,
        );
        p.hit_with(
            mx + 24,
            confirm_y,
            bw,
            BTN_H,
            12,
            Action::ConfirmRemoveSecondaryLocation,
            false,
            Hover::Danger,
        );
        p.hit_with(
            mx + 24,
            cancel_y,
            bw,
            BTN_H,
            12,
            Action::CancelRemoveSecondaryLocation,
            false,
            Hover::Soft,
        );
    } else {
        let by = my + mh - 24 - BTN_H;
        let rw = button_width(p, "ui.remove", Some(Icon::Trash)) + 8;
        let cancel_w = 120;
        let confirm = button(
            p,
            mx + mw - 24 - rw,
            by,
            Some(rw),
            "ui.remove",
            Some(Icon::Trash),
            Btn::Danger,
            dialog_bg,
            None,
        );
        let cancel = button(
            p,
            mx + mw - 24 - rw - 10 - cancel_w,
            by,
            Some(cancel_w),
            "ui.cancel",
            None,
            Btn::Ghost,
            dialog_bg,
            None,
        );
        p.hit_with(
            mx + mw - 24 - confirm,
            by,
            confirm,
            BTN_H,
            12,
            Action::ConfirmRemoveSecondaryLocation,
            false,
            Hover::Danger,
        );
        p.hit_with(
            mx + mw - 24 - rw - 10 - cancel,
            by,
            cancel,
            BTN_H,
            12,
            Action::CancelRemoveSecondaryLocation,
            false,
            Hover::Soft,
        );
    }
}

pub fn remove_dialog(p: &mut Painter, lay: &Layout, game_name: &str, offset: i32) {
    // The sidebar is painted once at the top of the page; the content scrolls.
    p.fill(0, 0, lay.side_w, lay.h, Color::rgba(0, 0, 0, 150));
    p.fill(
        lay.side_w,
        offset,
        lay.w - lay.side_w,
        lay.h,
        Color::rgba(0, 0, 0, 150),
    );
    let mw = 500.min(lay.w - lay.side_w - 24);
    let mh = if lay.mw < 400 { 288 } else { 252 };
    let mx = lay.side_w + (lay.w - lay.side_w - mw) / 2;
    let my = offset + (lay.h - mh) / 2;
    p.shadow(mx, my, mw, mh, 20, 28, 160);
    p.rrect(mx, my, mw, mh, 20, Color::rgb(0x17, 0x14, 0x21));
    p.rrect_line(mx, my, mw, mh, 20, alpha(Color::WHITE, 34));
    icon_badge(p, mx + 24, my + 24, 44, Icon::Trash, RED, RED_DARK);
    p.text_fit(
        mx + 84,
        my + 24,
        24,
        "ui.remove_from_library",
        17.0,
        W::Semi,
        TXT,
        mw - 108,
    );
    let name = p.ellipsize(game_name, 13.5, W::Med, mw - 108);
    p.text(mx + 84, my + 50, 20, &name, 13.5, W::Med, VIO_HI);
    p.paragraph(
        mx + 24,
        my + 88,
        mw - 48,
        20,
        "ui.only_the_amethys_entry_is",
        13.0,
        W::Reg,
        MUT,
        3,
    );
    let dialog_bg = Color::rgb(0x17, 0x14, 0x21);
    if mw < 400 {
        let bw = mw - 48;
        let cancel_y = my + mh - 24 - BTN_H;
        let confirm_y = cancel_y - BTN_H - 8;
        button(
            p,
            mx + 24,
            confirm_y,
            Some(bw),
            "ui.remove",
            Some(Icon::Trash),
            Btn::Danger,
            dialog_bg,
            None,
        );
        button(
            p,
            mx + 24,
            cancel_y,
            Some(bw),
            "ui.cancel",
            None,
            Btn::Ghost,
            dialog_bg,
            None,
        );
        p.hit_with(
            mx + 24,
            confirm_y,
            bw,
            BTN_H,
            12,
            Action::ConfirmRemoveGame,
            false,
            Hover::Danger,
        );
        p.hit_with(
            mx + 24,
            cancel_y,
            bw,
            BTN_H,
            12,
            Action::CancelRemoveGame,
            false,
            Hover::Soft,
        );
    } else {
        let by = my + mh - 24 - BTN_H;
        let rw = button_width(p, "ui.remove", Some(Icon::Trash)) + 8;
        let cancel_w = 120;
        let confirm = button(
            p,
            mx + mw - 24 - rw,
            by,
            Some(rw),
            "ui.remove",
            Some(Icon::Trash),
            Btn::Danger,
            dialog_bg,
            None,
        );
        let cancel = button(
            p,
            mx + mw - 24 - rw - 10 - cancel_w,
            by,
            Some(cancel_w),
            "ui.cancel",
            None,
            Btn::Ghost,
            dialog_bg,
            None,
        );
        p.hit_with(
            mx + mw - 24 - confirm,
            by,
            confirm,
            BTN_H,
            12,
            Action::ConfirmRemoveGame,
            false,
            Hover::Danger,
        );
        p.hit_with(
            mx + mw - 24 - rw - 10 - cancel,
            by,
            cancel,
            BTN_H,
            12,
            Action::CancelRemoveGame,
            false,
            Hover::Soft,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(platform: &str) -> IpcGameEntry {
        IpcGameEntry {
            id: platform.to_owned(),
            name: "Fixture".to_owned(),
            platform: platform.to_owned(),
            platform_id: None,
            catalogue_game_id: Some("3000".to_owned()),
            catalogue_metadata: None,
            install_path: ".".to_owned(),
            install_locations: Vec::new(),
            executable: None,
        }
    }

    #[test]
    fn responsive_layout_remains_inside_supported_window_sizes_and_aspect_ratios() {
        // Physical drawable sizes, including 1440p/4K, ultrawide, compact and
        // non-16:9 windows encountered while the user drags a resize handle.
        let sizes = [
            (360, 200),
            (800, 600),
            (1024, 600),
            (1280, 720),
            (1280, 1024),
            (1600, 900),
            (1920, 1080),
            (2560, 1080),
            (2560, 1440),
            (3440, 1440),
            (3840, 2160),
        ];

        for (width, height) in sizes {
            let layout = Layout::new(width, height);
            assert!(layout.scale.is_finite() && layout.scale > 0.0);
            assert!(
                layout.w > 0 && layout.h > 0,
                "invalid logical size at {width}x{height}"
            );
            assert!(layout.side_w > 0 && layout.mx >= layout.side_w);
            assert!(layout.mw >= 160, "content collapsed at {width}x{height}");
            assert!(
                layout.mx + layout.mw <= layout.w,
                "content exceeds logical width at {width}x{height}: {:?}",
                layout
            );
            assert!((1..=8).contains(&layout.columns()));
            assert!(layout.card_width() > 0);
        }
    }

    fn named(name: &str, platform: &str) -> IpcGameEntry {
        let mut g = game(platform);
        g.name = name.to_owned();
        g.id = format!("{name}-{platform}");
        g
    }

    fn empty_install_choices() -> &'static std::collections::HashMap<String, String> {
        static EMPTY: std::sync::OnceLock<std::collections::HashMap<String, String>> =
            std::sync::OnceLock::new();
        EMPTY.get_or_init(std::collections::HashMap::new)
    }

    fn view<'a>(
        games: &'a [IpcGameEntry],
        statuses: &'a [GameStatus],
        filter: usize,
        sort: usize,
        query: &'a str,
    ) -> LibraryView<'a> {
        LibraryView {
            games,
            statuses,
            selected_install_paths: empty_install_choices(),
            detected: &[],
            scanning: false,
            loading: false,
            refreshing: false,
            mutating: false,
            progress: None,
            scan_found: None,
            filter,
            status_filter: 0,
            sort,
            query,
            search_focused: false,
            core_error: None,
            limit: 48,
        }
    }

    #[test]
    fn compact_sidebar_navigation_fits_the_minimum_window_without_overlaps() {
        let positions = compact_sidebar_nav_positions(200);
        assert_eq!(positions, [64, 106, 148]);
        for pair in positions.windows(2) {
            assert!(pair[0] + 36 + 6 <= pair[1]);
        }
        assert!(positions[2] + 36 <= 200 - 16);
        assert!(positions[2] + 36 < 200 - 10 - 3);
    }

    #[test]
    fn compact_sidebar_navigation_expands_gaps_on_taller_windows() {
        let positions = compact_sidebar_nav_positions(520);
        assert_eq!(positions, [64, 124, 184]);
        assert!(positions[2] + 36 <= 520 - 16);
    }

    #[test]
    fn hsv_colour_conversion_round_trips_primary_and_custom_colours() {
        assert_eq!(hsv_to_rgb(0.0, 1.0, 1.0), 0xFF0000);
        assert_eq!(hsv_to_rgb(120.0, 1.0, 1.0), 0x00FF00);
        assert_eq!(hsv_to_rgb(240.0, 1.0, 1.0), 0x0000FF);
        assert_eq!(hsv_to_rgb(360.0, 1.0, 1.0), 0xFF0000);
        for rgb in [0xB59BFF, 0x2DD4BF, 0xF97316, 0x123456, 0xFFFFFF, 0x000000] {
            let (h, s, v) = rgb_to_hsv(rgb);
            assert_eq!(
                hsv_to_rgb(h, s, v),
                rgb,
                "RGB round-trip failed for {rgb:06X}"
            );
        }
    }

    #[test]
    fn settings_exposes_account_management_alongside_desktop_preferences() {
        assert_eq!(SETTINGS_CATEGORIES.len(), 4);
        assert_eq!(SETTINGS_CATEGORIES[0].title, "ui.general");
        assert_eq!(SETTINGS_CATEGORIES[1].title, "ui.appearance_and_language");
        assert_eq!(SETTINGS_CATEGORIES[2].title, "ui.games_library");
        assert_eq!(SETTINGS_CATEGORIES[3].title, "account.mon_compte");
        assert_eq!(settings_category_index(0), 0);
        assert_eq!(settings_category_index(1), 1);
        assert_eq!(settings_category_index(99), 3);
    }

    #[test]
    fn card_cover_height_keeps_a_fixed_portrait_ratio() {
        for width in [1, 188, 240, 320, 400, 640] {
            assert_eq!(cover_height(width), width * 4 / 3);
            assert!(cover_height(width) >= width);
        }
    }

    #[test]
    fn platform_filters_are_unique_trimmed_and_sorted() {
        let games = [
            game("Steam"),
            game(" Epic Games "),
            game("steam"),
            game("GOG"),
            game(""),
            game("   "),
        ];
        assert_eq!(
            library_platforms(&games),
            vec![
                "Epic Games".to_owned(),
                "GOG".to_owned(),
                "Steam".to_owned()
            ]
        );
    }

    #[test]
    fn empty_library_has_no_platform_filters() {
        assert!(library_platforms(&[]).is_empty());
    }

    #[test]
    fn search_matches_multiple_terms_across_local_and_catalogue_metadata() {
        let mut entry = game("Steam");
        entry.name = "Hollow Knight".to_owned();
        entry.install_path = "C:/Games/HollowKnight".to_owned();
        entry.catalogue_game_id = Some("amethys-3000".to_owned());
        entry.catalogue_metadata = Some(amethys_ipc::IpcGameMetadata {
            genres: vec!["Metroidvania".to_owned(), "Action".to_owned()],
            developer: Some("Team Cherry".to_owned()),
            publisher: Some("Fictional Publisher".to_owned()),
            release_date: Some("2017-02-24".to_owned()),
            description: Some("Explore a forgotten underground kingdom.".to_owned()),
        });

        assert!(library_matches_query(&entry, "hollow steam"));
        assert!(library_matches_query(&entry, "C:/Games knight"));
        assert!(library_matches_query(&entry, "metroidvania action"));
        assert!(library_matches_query(&entry, "team cherry"));
        assert!(library_matches_query(&entry, "fictional publisher"));
        assert!(library_matches_query(&entry, "2017-02"));
        assert!(library_matches_query(&entry, "forgotten kingdom"));
        assert!(library_matches_query(&entry, "amethys-3000"));
        assert!(!library_matches_query(&entry, "hollow epic"));
        assert!(!library_matches_query(&entry, "publisher unknown"));
        assert!(library_matches_query(&entry, "  "));
    }

    #[test]
    fn product_store_button_is_disabled_when_no_official_url_exists() {
        assert_eq!(product_store_cta_label(false, false), "ui.no_stores_listed");
        assert_eq!(
            product_store_cta_label(true, false),
            "ui.no_official_link_available"
        );
        assert_eq!(product_store_cta_label(true, true), "ui.find_game");
    }

    #[test]
    fn search_remains_compatible_with_games_without_catalogue_metadata() {
        let entry = game("Steam");
        assert!(library_matches_query(&entry, "fixture steam"));
        assert!(!library_matches_query(&entry, "metroidvania"));
    }

    #[test]
    fn visible_games_filter_by_platform_then_sort_by_name() {
        let games = [
            named("Zelda", "GOG"),
            named("Alpha", "Steam"),
            named("Beta", "Steam"),
        ];
        let statuses: Vec<GameStatus> = games
            .iter()
            .map(|_| crate::status::classify(true, true, None))
            .collect();
        // platforms sorted: GOG (1), Steam (2)
        assert_eq!(
            visible_games(&view(&games, &statuses, 2, 0, "")),
            vec![1, 2]
        );
        assert_eq!(
            visible_games(&view(&games, &statuses, 0, 0, "")),
            vec![1, 2, 0]
        );
        assert_eq!(
            visible_games(&view(&games, &statuses, 0, 0, "zel")),
            vec![0]
        );
    }

    #[test]
    fn availability_filters_distinguish_ready_setup_invalid_and_missing_games() {
        let games = [
            named("Ready", "Steam"),
            named("Setup", "Steam"),
            named("Invalid", "GOG"),
            named("Missing", "GOG"),
        ];
        let statuses = vec![
            crate::status::classify(true, true, None),
            crate::status::classify(true, false, Some("No executable".into())),
            crate::status::classify(true, true, Some("Invalid executable".into())),
            crate::status::classify(false, true, Some("Folder missing".into())),
        ];
        let mut current = view(&games, &statuses, 0, 0, "");
        current.status_filter = 1;
        assert_eq!(visible_games(&current), vec![0]);
        current.status_filter = 2;
        assert_eq!(visible_games(&current), vec![1]);
        current.status_filter = 3;
        assert_eq!(visible_games(&current), vec![2]);
        current.status_filter = 4;
        assert_eq!(visible_games(&current), vec![3]);
        current.status_filter = 99;
        assert!(
            visible_games(&current).is_empty(),
            "unknown persisted or IPC status filters must fail closed instead of showing every game",
        );
    }

    #[test]
    fn availability_filter_combines_with_platform_and_text_search() {
        let games = [
            named("Ready Steam", "Steam"),
            named("Ready GOG", "GOG"),
            named("Setup Steam", "Steam"),
        ];
        let statuses = vec![
            crate::status::classify(true, true, None),
            crate::status::classify(true, true, None),
            crate::status::classify(true, false, Some("No executable".into())),
        ];
        let mut current = view(&games, &statuses, 2, 0, "ready");
        current.status_filter = 1;
        assert_eq!(visible_games(&current), vec![0]);
    }

    #[test]
    fn out_of_range_filter_falls_back_to_all_games() {
        let games = [named("A", "Steam"), named("B", "GOG")];
        let statuses: Vec<GameStatus> = games
            .iter()
            .map(|_| crate::status::classify(true, true, None))
            .collect();
        assert_eq!(visible_games(&view(&games, &statuses, 99, 0, "")).len(), 2);
    }

    #[test]
    fn equal_library_sort_keys_use_a_stable_game_id_tiebreaker() {
        let games = [named("Same title", "Steam"), named("Same title", "GOG")];
        let statuses: Vec<GameStatus> = games
            .iter()
            .map(|_| crate::status::classify(true, true, None))
            .collect();

        // Both entries have the same title and status. Their stable IDs keep
        // the order independent from the order returned by SQLite/IPC.
        assert_eq!(
            visible_games(&view(&games, &statuses, 0, 0, "")),
            vec![1, 0]
        );
        assert_eq!(
            visible_games(&view(&games, &statuses, 0, 2, "")),
            vec![1, 0]
        );
    }

    #[test]
    fn library_sort_exposes_only_name_and_platform_orders() {
        let games = [
            named("Zulu", "GOG"),
            named("Alpha", "Steam"),
            named("Beta", "GOG"),
        ];
        let statuses = vec![
            crate::status::classify(false, true, Some("x".into())),
            crate::status::classify(true, true, None),
            crate::status::classify(true, false, Some("y".into())),
        ];

        assert_eq!(
            visible_games(&view(&games, &statuses, 0, 0, "")),
            vec![1, 2, 0]
        );
        assert_eq!(
            visible_games(&view(&games, &statuses, 0, 1, "")),
            vec![2, 0, 1]
        );
        // The removed third option safely falls back to the default name order.
        assert_eq!(
            visible_games(&view(&games, &statuses, 0, 2, "")),
            vec![1, 2, 0]
        );
    }

    #[test]
    fn large_libraries_keep_all_games_filterable_and_name_sorted() {
        let games: Vec<_> = (0..256)
            .rev()
            .map(|index| named(&format!("Game {index:03}"), "Steam"))
            .collect();
        let statuses: Vec<GameStatus> = games
            .iter()
            .map(|_| crate::status::classify(true, true, None))
            .collect();
        let visible = visible_games(&view(&games, &statuses, 0, 0, ""));
        assert_eq!(visible.len(), 256);
        assert_eq!(games[visible[0]].name, "Game 000");
        assert_eq!(
            games[*visible.last().expect("non-empty library")].name,
            "Game 255"
        );
        // Search is intentionally substring-based, so it also matches
        // names such as "Game 025" and "Game 125".
        assert_eq!(
            visible_games(&view(&games, &statuses, 0, 0, "game 25")).len(),
            9
        );
    }

    #[test]
    fn very_large_libraries_remain_filterable_and_deterministically_sorted() {
        let games: Vec<_> = (0..4096)
            .rev()
            .map(|index| named(&format!("Game {index:04}"), "Steam"))
            .collect();
        let statuses: Vec<GameStatus> = games
            .iter()
            .map(|_| crate::status::classify(true, true, None))
            .collect();

        let all = visible_games(&view(&games, &statuses, 0, 0, ""));
        assert_eq!(all.len(), 4096);
        assert_eq!(games[all[0]].name, "Game 0000");
        assert_eq!(
            games[*all.last().expect("non-empty library")].name,
            "Game 4095"
        );

        let exact = visible_games(&view(&games, &statuses, 0, 0, "game 4095"));
        assert_eq!(exact.len(), 1);
        assert_eq!(games[exact[0]].name, "Game 4095");
    }

    fn store_identity(store: &str, url: Option<&str>) -> IpcCatalogStoreIdentity {
        IpcCatalogStoreIdentity {
            store: store.to_owned(),
            external_id: Some("42".to_owned()),
            name: Some(store.to_owned()),
            url: url.map(str::to_owned),
        }
    }

    #[test]
    fn product_cta_never_falls_back_to_another_store_than_the_selected_price() {
        let stores = [
            store_identity("steam", Some("https://store.steampowered.com/app/42/")),
            store_identity("gog", Some("https://www.gog.com/game/example")),
        ];
        assert_eq!(store_action_index(&stores, Some("GOG")), Some(1));
        assert_eq!(store_action_index(&stores, Some("missing")), None);
        assert_eq!(store_action_index(&stores, None), Some(0));

        let mut missing_product_id =
            store_identity("steam", Some("https://store.steampowered.com/app/42/"));
        missing_product_id.external_id = None;
        assert_eq!(
            store_action_index(&[missing_product_id], None),
            None,
            "a URL without a non-empty external product ID is not a purchasable identity",
        );

        let selected_without_url = [
            store_identity("steam", None),
            store_identity("gog", Some("https://www.gog.com/game/example")),
        ];
        assert_eq!(
            store_action_index(&selected_without_url, Some("steam")),
            None,
            "a Steam price must not link to GOG just because Steam has no URL",
        );
        assert_eq!(store_action_index(&selected_without_url, None), Some(1));
    }

    #[test]
    fn store_status_label_explains_loading_online_and_offline_cache_states() {
        assert_eq!(
            store_status_label(
                true,
                true,
                Some("v3"),
                Some(100),
                crate::locale::DEFAULT_LOCALE
            ),
            "Mise à jour de la boutique…",
        );
        assert_eq!(
            store_status_label(
                false,
                true,
                Some("v3"),
                Some(100),
                crate::locale::DEFAULT_LOCALE
            ),
            "Catalogue local hors ligne · version v3 · 100 jeux",
        );
        assert_eq!(
            store_status_label(false, true, None, None, crate::locale::DEFAULT_LOCALE),
            "Catalogue local hors ligne",
        );
        assert_eq!(
            store_status_label(
                false,
                false,
                Some("v3"),
                Some(100),
                crate::locale::DEFAULT_LOCALE
            ),
            "Catalogue v3 · 100 jeux",
        );
        let english = crate::locale::locale_index("en-US").expect("English locale");
        assert_eq!(
            store_status_label(false, false, Some("v3"), Some(100), english),
            "Catalogue v3 · 100 games",
        );
        assert_eq!(
            store_status_label(false, true, Some("v3"), Some(100), english),
            "Local catalogue offline · version v3 · 100 games",
        );
    }

    #[test]
    fn invalid_library_status_filters_fail_closed() {
        assert!(library_status_filter_matches(None, 0));
        assert!(!library_status_filter_matches(None, 5));
        assert!(!library_status_filter_matches(None, usize::MAX));
    }

    #[test]
    fn card_columns_adapt_to_window_width() {
        assert!((Layout::new(1600, 900).scale - 1.08).abs() < 0.001);
        assert_eq!(Layout::new(1280, 800).columns(), 5);
        assert_eq!(Layout::new(1600, 900).columns(), 5);
        assert_eq!(Layout::new(1920, 1080).columns(), 5);
        assert_eq!(Layout::new(2560, 1440).columns(), 6);
        assert_eq!(Layout::new(3840, 2160).columns(), 8);
        assert!(Layout::new(1100, 700).columns() < Layout::new(1600, 900).columns());
        assert!(Layout::new(960, 600).columns() >= 2);
        let wide = Layout::new(1600, 900);
        assert!(wide.card_width() * wide.columns() + GAP * (wide.columns() - 1) <= wide.mw);

        let compact = Layout::new(720, 520);
        assert!(compact.compact());
        assert_eq!(compact.side_w, 72);
        assert_eq!(compact.mx, 92);
        assert_eq!(compact.mw, 638);
        assert!((Layout::new(1920, 1080).scale - 1.296).abs() < 0.001);
        assert!(Layout::new(3840, 2160).scale <= 1.58);
        assert!(compact.card_width() >= MIN_CARD_W);
        let tiny = Layout::new(360, 420);
        assert_eq!(tiny.columns(), 1);
        assert_eq!(tiny.side_w, 72);
        assert!(tiny.mw < compact.mw);
        assert_eq!(Layout::new(1200, 400).side_w, 72);
    }

    #[test]
    fn store_genre_filters_are_non_empty_and_case_insensitively_unique() {
        assert!(STORE_GENRE_FILTERS
            .iter()
            .all(|genre| !genre.trim().is_empty()));
        let mut normalized = STORE_GENRE_FILTERS
            .iter()
            .map(|genre| genre.to_lowercase())
            .collect::<Vec<_>>();
        normalized.sort();
        normalized.dedup();
        assert_eq!(normalized.len(), STORE_GENRE_FILTERS.len());
    }

    #[test]
    fn store_genre_filter_indices_are_bounded_by_the_available_genres() {
        assert_eq!(STORE_GENRE_FILTERS.first(), Some(&"Action"));
        assert_eq!(STORE_GENRE_FILTERS.last(), Some(&"Strategy"));
        assert!(STORE_GENRE_FILTERS.get(STORE_GENRE_FILTERS.len()).is_none());
    }

    #[test]
    fn store_empty_state_explains_active_genre_filters() {
        assert_eq!(
            store_empty_state_labels("", false, 1),
            ("ui.no_games_in_this_genre", "ui.try_another_genre_or_clear",),
        );
    }

    #[test]
    fn store_empty_state_prioritizes_search_and_recommendation_context() {
        assert_eq!(
            store_empty_state_labels("  hollow knight  ", false, 1).0,
            "ui.no_games_found",
        );
        assert_eq!(
            store_empty_state_labels("  hollow knight  ", true, 0).0,
            "ui.no_games_found",
            "an active search must take precedence over a stale recommendation flag",
        );
        assert_eq!(
            store_empty_state_labels("", true, 1).0,
            "ui.no_games_in_this_genre",
            "an explicit genre filter must take precedence over recommendation context",
        );
        assert_eq!(
            store_empty_state_labels("", true, 0).0,
            "ui.no_personalised_recommendations",
        );
        assert_eq!(
            store_empty_state_labels("", false, 0).0,
            "ui.the_catalogue_is_ready_to",
        );
    }

    #[test]
    fn plural_follows_french_rules() {
        assert_eq!(
            plural(0, "ui.games_word_one", "ui.games_word_other"),
            "0 jeu"
        );
        assert_eq!(
            plural(1, "ui.games_word_one", "ui.games_word_other"),
            "1 jeu"
        );
        assert_eq!(
            plural(2, "ui.games_word_one", "ui.games_word_other"),
            "2 jeux"
        );
    }
}
