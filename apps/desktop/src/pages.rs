//! The Amethys Launcher pages, drawn with GhostEngine primitives only.
//!
//! Every page adapts to the real window width through [`Layout`]. All text
//! shown here comes from Amethys Core, the local filesystem or the discovery
//! service: nothing is invented. Features that do not exist yet are shown as
//! unavailable instead of being simulated.

use crate::gfx::*;
use crate::status::{GameStatus, StatusKind};
use amethys_ipc::{IpcCatalogGameDetail, IpcCatalogSearchEntry, IpcGameEntry};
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
}

pub struct SidebarInfo {
    pub core_ok: bool,
    pub core_loading: bool,
    pub core_refreshing: bool,
    pub game_count: usize,
}

// ------------------------------------------------------------- small helpers
fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n > 1 { many } else { one })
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
            (positions[1], Icon::Gem, Active::Store, Page::Store),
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
        let status_color = if info.core_loading {
            VIO_HI
        } else if info.core_ok {
            GREEN
        } else {
            AMBER
        };
        p.circle(sw / 2, vh - 10, 3, status_color);
        return;
    }

    p.icon(Icon::Gem, 24, 24, 30, VIO, SIDE);
    p.text(64, 24, 30, "Amethys", 21.0, W::Disp, TXT);
    p.text(28, 84, 16, "NAVIGATION", 10.5, W::Semi, FAINT);
    let count = info.game_count.to_string();
    nav_item(
        p,
        106,
        "Bibliothèque",
        Icon::Library,
        active == Active::Library,
        Some((&count, true)),
        Page::Library,
    );
    nav_item(
        p,
        156,
        "Boutique",
        Icon::Gem,
        active == Active::Store,
        None,
        Page::Store,
    );
    nav_item(
        p,
        vh - 144,
        "Paramètres",
        Icon::Gear,
        active == Active::Settings,
        None,
        Page::Settings,
    );

    let (fx, fy, fw, fh) = (14, vh - 84, sw - 28, 62);
    p.rrect(fx, fy, fw, fh, 14, PANEL);
    p.rrect_line(fx, fy, fw, fh, 14, alpha(Color::WHITE, 15));
    let (dot, title, sub) = if info.core_loading && info.core_refreshing {
        (
            VIO_HI,
            "Actualisation Core",
            "Mise à jour de la bibliothèque…".to_owned(),
        )
    } else if info.core_loading {
        (
            VIO_HI,
            "Connexion à Core",
            "Chargement de la bibliothèque…".to_owned(),
        )
    } else if info.core_ok {
        (
            GREEN,
            "Core connecté",
            format!("{} en local", plural(info.game_count, "jeu", "jeux")),
        )
    } else {
        (AMBER, "Core hors ligne", "Connexion impossible".to_owned())
    };
    p.circle(fx + 20, fy + 22, 5, alpha(dot, 70));
    p.circle(fx + 20, fy + 22, 3, dot);
    p.text(fx + 34, fy + 11, 22, title, 13.0, W::Semi, TXT);
    p.text(fx + 34, fy + 33, 18, &sub, 12.0, W::Reg, MUT);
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
        p.text(x + 42, y, BTN_H, "Rechercher un jeu…", 13.5, W::Reg, FAINT);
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
    let labels = ["Nom", "Plateforme"];
    let widths: Vec<i32> = labels
        .iter()
        .map(|l| p.width(l, 12.5, W::Semi).round() as i32 + 26)
        .collect();
    let total: i32 = widths.iter().sum::<i32>() + 8;
    let x0 = right - total;
    let cap_w = p.width("Trier par", 12.5, W::Reg).round() as i32;
    p.text(x0 - cap_w - 12, y, 34, "Trier par", 12.5, W::Reg, FAINT);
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
    let labels = ["Nom", "Plateforme"];
    let inner: i32 = labels
        .iter()
        .map(|l| p.width(l, 12.5, W::Semi).round() as i32 + 26)
        .sum();
    inner + 8 + p.width("Trier par", 12.5, W::Reg).round() as i32 + 12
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
        chip(p, x + 10, y + 38, "VISUEL TEMPORAIRE", cw - 20);
    }

    chip(p, x + 10, y + 10, &game.platform, cw - 60);
    // Use the persistent catalogue identity for numbering, never the
    // temporary position in a filtered or sorted Vec.
    if let Some(number) = game.catalogue_game_id.as_deref().filter(|value| {
        !value.is_empty() && value.chars().all(|character| character.is_ascii_digit())
    }) {
        chip(p, x + cw - 76, y + 38, &format!("#{number}"), 66);
    }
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
    p.text(mx, 28, 42, "Bibliothèque", 34.0, W::Disp, TXT);
    // ---- toolbar: search, refresh, detect
    let refresh_w = button_width(p, "Actualiser", Some(Icon::Refresh));
    let scan_label = if view.scanning {
        "Annuler"
    } else {
        "Détecter les jeux"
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
                "Opération…"
            } else {
                "Actualiser"
            },
            Some(Icon::Refresh),
        );
    } else {
        button(
            p,
            actions_x,
            actions_y,
            Some(refresh_w),
            "Actualiser",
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
                "Opération en cours"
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
            "Détection des jeux installés",
            14.0,
            W::Semi,
            TXT,
        );
        let (label, ratio) = match view.progress {
            Some(pr) => (
                format!(
                    "{} · {}/{} sources · {} trouvé(s)",
                    pr.source, pr.completed, pr.total, pr.found
                ),
                if pr.total > 0 {
                    pr.completed as f32 / pr.total as f32
                } else {
                    0.0
                },
            ),
            None => ("Préparation de l'analyse…".to_owned(), 0.0),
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
            p.text(mx + 76, y + 16, 24, "Core indisponible", 15.0, W::Semi, TXT);
            p.paragraph(mx + 20, y + 72, msg_w, 19, error, 12.5, W::Reg, MUT, 3);
            if view.loading {
                button_disabled(
                    p,
                    mx + 20,
                    y + h - 20 - BTN_H,
                    "Réessayer",
                    Some(Icon::Refresh),
                );
            } else {
                button(
                    p,
                    mx + 20,
                    y + h - 20 - BTN_H,
                    Some(120),
                    "Réessayer",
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
                "Connexion à Amethys Core impossible",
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
                    "Réessayer",
                    Some(Icon::Refresh),
                );
            } else {
                button(
                    p,
                    mx + mw - 20 - 120,
                    y + (h - BTN_H) / 2,
                    Some(120),
                    "Réessayer",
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
            "Chargement de la bibliothèque",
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
            "Connexion au service local et récupération de vos jeux. Cette opération ne bloque pas l'ouverture du launcher.",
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
            "Tous",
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
            Some(("Détecter les jeux", Action::ScanGames, Btn::Primary))
        };
        y += empty_state(p, mx, y, mw, Icon::Gem, "Votre bibliothèque est vide", "Lancez la détection pour retrouver les jeux déjà installés sur vos plateformes prises en charge. Rien n'est modifié sur votre disque.", cta) + GAP;
    } else if !games.is_empty() && visible.is_empty() {
        let filters_active =
            !view.query.trim().is_empty() || view.status_filter != 0 || view.filter != 0;
        let (title, desc, cta) = if filters_active {
            (
                "Aucun résultat",
                "Aucun jeu ne correspond à l'ensemble de vos critères. Réinitialisez la recherche et les filtres pour retrouver toute votre bibliothèque.",
                ("Réinitialiser les filtres", Action::ClearLibraryFilters),
            )
        } else {
            (
                "Aucun jeu pour ce filtre",
                "Aucun jeu enregistré ne correspond à cette sélection.",
                ("Afficher tous les jeux", Action::LibFilter(0)),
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
                &format!(
                    "{} sur {} affichés",
                    visible.len(),
                    plural(games.len(), "jeu", "jeux")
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
            let label = format!("Afficher {} de plus", plural(more, "jeu", "jeux"));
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
                &format!("{shown} affichés sur {}", visible.len()),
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
        p.text(mx, y, 30, "Installations détectées", 22.0, W::Disp, TXT);
        p.text_right(
            mx + mw,
            y,
            30,
            &format!("{} à importer", view.detected.len()),
            13.0,
            W::Reg,
            MUT,
        );
        y += 42;
        let bulk_label = format!("Tout importer ({})", view.detected.len());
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
                    button_disabled(p, mx + mw - 18 - 92, y + 8, "En cours…", None);
                } else {
                    button(
                        p,
                        mx + mw - 18 - 92,
                        y + 8,
                        Some(92),
                        "Importer",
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
                    button_disabled(p, mx + mw - 18 - 112, y + 13, "En cours…", None);
                } else {
                    button(
                        p,
                        mx + mw - 18 - 112,
                        y + 13,
                        Some(112),
                        "Importer",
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
            p.text(mx, y + 2, 20, &format!("{DETECTED_LIMIT} premières installations affichées sur {}. Importez-les pour faire apparaître les suivantes.", view.detected.len()), 12.0, W::Reg, MUT);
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
            "Aucune nouvelle installation à importer.",
            14.0,
            W::Med,
            TXT,
        );
        y += 72 + GAP;
    }
    y + 40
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
        "Bibliothèque",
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
            "Aucun jeu sélectionné",
            "Retournez à la bibliothèque pour choisir un jeu.",
            Some((
                "Retour à la bibliothèque",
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
                label: "Lancer",
                icon: Icon::Play,
                kind: Btn::Primary,
                action: Some(Action::LaunchGame(view.index)),
            }
        } else {
            Act {
                label: "Lancer indisponible",
                icon: Icon::Play,
                kind: Btn::Secondary,
                action: None,
            }
        },
        Act {
            label: "Exécutable",
            icon: Icon::Edit,
            kind: Btn::Secondary,
            action: Some(Action::EditExecutable),
        },
        Act {
            label: "Ouvrir le dossier",
            icon: Icon::Folder,
            kind: Btn::Ghost,
            action: Some(Action::OpenGameFolder(view.index)),
        },
        Act {
            label: "Jaquette",
            icon: Icon::Image,
            kind: Btn::Ghost,
            action: Some(Action::ChangeGameCover),
        },
        Act {
            label: "Par défaut",
            icon: Icon::Refresh,
            kind: Btn::Ghost,
            action: Some(Action::ResetGameCover),
        },
        Act {
            label: "Retirer",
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
            "Configurer l'exécutable",
            16.0,
            W::Semi,
            TXT,
        );
        p.text_fit(mx + 24, y + 44, 20, "Chemin relatif au dossier du jeu (ex. bin/game.exe), ou chemin absolu situé dans ce dossier.", 12.5, W::Reg, MUT, mw - 48);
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
                "Enregistrer",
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
                "Annuler",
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
                "Enregistrer",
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
                "Annuler",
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
            None => ("Non configuré".to_owned(), AMBER),
        };
        let (avail_text, avail_color, avail_icon) = match &status.block_reason {
            None => ("Prêt à lancer".to_owned(), GREEN, Icon::Check),
            Some(reason) => (reason.clone(), AMBER, Icon::Alert),
        };
        let (dir_text, dir_color, dir_icon) = if status.directory_exists {
            ("Présent sur le disque", GREEN, Icon::Check)
        } else {
            (
                "Indisponible — disque déconnecté, déplacé ou accès refusé",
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
        p.text(lx + 24, ly + 18, 24, "Installation", 16.0, W::Semi, TXT);
        let mut ry = ly + 54;
        ry += info_row(
            p,
            lx + 24,
            ry,
            inner,
            true,
            "Dossier d'installation",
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
            "État du dossier",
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
            "Exécutable configuré",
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
            "Disponibilité",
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
            "Autres installations détectées",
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
                &format!("Emplacement secondaire {}", index + 1),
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
                "État de cette copie",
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
                    "Retirer",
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
            "Choisir l'installation à lancer",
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
                if selected {
                    "Sélectionnée"
                } else {
                    "Utiliser"
                },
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
                        "Définir principale",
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
                        "Dossier absent",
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
        p.text(lx + 24, ly + 18, 24, "À propos", 16.0, W::Semi, TXT);
        let mut ay = ly + 54;
        if let Some(m) = metadata {
            ay += info_row(
                p,
                lx + 24,
                ay,
                inner,
                true,
                "Développeur",
                m.developer.as_deref().unwrap_or("Non renseigné"),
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
                "Éditeur",
                m.publisher.as_deref().unwrap_or("Non renseigné"),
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
                "Date de sortie",
                m.release_date.as_deref().unwrap_or("Non renseignée"),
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
                "Aucune métadonnée catalogue n'est encore associée à ce jeu.",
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
                "Game ID Amethys",
                game.catalogue_game_id
                    .clone()
                    .unwrap_or_else(|| "Non attribué".to_owned()),
            ),
            ("ID d'installation locale", game.id.clone()),
            (
                "Identifiant de plateforme",
                game.platform_id
                    .clone()
                    .unwrap_or_else(|| "Non fourni".to_owned()),
            ),
        ];
        let h = 80 + rows.len() as i32 * 54 + 10;
        panel(p, rx, ry, tech_w, h, 18);
        p.text(
            rx + 24,
            ry + 18,
            24,
            "Détails techniques",
            16.0,
            W::Semi,
            TXT,
        );
        p.text_fit(
            rx + 24,
            ry + 42,
            18,
            "Pour le diagnostic et le support",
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
    "Role-playing (RPG)",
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
    pub promotions: bool,
    pub loading: bool,
    pub catalog_version: Option<&'a str>,
    pub game_count: Option<u64>,
    pub offline: bool,
    pub error: Option<&'a str>,
    pub detail: Option<&'a IpcCatalogGameDetail>,
}

fn store_empty_state_labels(
    query: &str,
    recommended: bool,
    genre_filter: usize,
) -> (&'static str, &'static str) {
    if !query.trim().is_empty() {
        (
            "Aucun jeu trouvé",
            "Essayez un autre titre ou vérifiez l’orthographe de votre recherche.",
        )
    } else if genre_filter != 0 {
        (
            "Aucun jeu dans ce genre",
            "Essayez un autre genre ou utilisez « Effacer » pour retirer les filtres.",
        )
    } else if recommended {
        (
            "Aucune recommandation personnalisée",
            "Essayez une recherche pour explorer les autres jeux du catalogue.",
        )
    } else {
        (
            "Le catalogue est prêt à explorer",
            "Synchronisez le catalogue pour charger les jeux disponibles.",
        )
    }
}

fn store_status_label(
    loading: bool,
    offline: bool,
    catalog_version: Option<&str>,
    game_count: Option<u64>,
) -> String {
    if loading {
        "Mise à jour de la boutique…".to_owned()
    } else if offline {
        match (catalog_version, game_count) {
            (Some(version), Some(count)) => {
                format!("Catalogue local hors ligne · version {version} · {count} jeux")
            }
            _ => "Catalogue local hors ligne".to_owned(),
        }
    } else if let (Some(version), Some(count)) = (catalog_version, game_count) {
        format!("Découvrez des jeux PC · Catalogue {version} · {count} jeux")
    } else {
        "Découvrez des jeux PC et explorez le catalogue Amethys".to_owned()
    }
}

/// Search stays in the same position for the initial paint and incremental key redraws.
const STORE_SEARCH_Y: i32 = 112;

/// Redraws only the store search control over the already-rendered page.
pub fn redraw_store_search(p: &mut Painter, lay: &Layout, query: &str, focused: bool) {
    let (mx, mw) = (lay.mx, lay.mw);
    let search_w = mw.max(120);
    let x = mx;
    let y = STORE_SEARCH_Y;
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
        p.text(x + 42, y, BTN_H, "Rechercher un jeu…", 13.5, W::Reg, FAINT);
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

fn promotion_discount_percent(current: u64, regular: u64) -> u64 {
    if regular == 0 {
        return 0;
    }
    let discount = (u128::from(regular.saturating_sub(current)) * 100 + u128::from(regular) / 2)
        / u128::from(regular);
    discount.min(100) as u64
}

fn promotion_discount_label(current: u64, regular: u64) -> String {
    let discount = promotion_discount_percent(current, regular);
    if discount == 0 {
        "OFFRE".to_owned()
    } else {
        format!("-{discount}%")
    }
}

fn format_promotion_price(minor: u64, currency: &str) -> String {
    let decimals = match currency {
        "BIF" | "CLP" | "DJF" | "GNF" | "ISK" | "JPY" | "KMF" | "KRW" | "PYG" | "RWF" | "UGX"
        | "UYI" | "VND" | "VUV" | "XAF" | "XOF" | "XPF" => 0,
        "BHD" | "IQD" | "JOD" | "KWD" | "LYD" | "OMR" | "TND" => 3,
        "CLF" | "UYW" => 4,
        _ => 2,
    };
    let divisor = 10_u64.pow(decimals);
    let whole = minor / divisor;
    if decimals == 0 {
        format!("{whole} {currency}")
    } else {
        let fraction = minor % divisor;
        format!(
            "{whole},{fraction:0width$} {currency}",
            width = decimals as usize
        )
    }
}

fn render_promotions(p: &mut Painter, lay: &Layout, view: &StoreView<'_>, mut y: i32) -> i32 {
    let (mx, mw) = (lay.mx, lay.mw);
    p.text(mx, y, 26, "Offres vérifiées", 21.0, W::Semi, TXT);
    let promotion_source_status = if view.offline {
        "Mode hors ligne : offres du cache local, encore dans leur période de validité"
    } else {
        "Prix issus de pages officielles, avec date de vérification et durée connue"
    };
    p.text_fit(
        mx,
        y + 28,
        20,
        promotion_source_status,
        12.0,
        W::Reg,
        MUT,
        mw,
    );
    if view.loading {
        button_disabled(p, mx + mw - 136, y - 2, "Actualiser", Some(Icon::Refresh));
    } else {
        button(
            p,
            mx + mw - 136,
            y - 2,
            Some(136),
            "Actualiser",
            Some(Icon::Refresh),
            Btn::Secondary,
            PANEL,
            Some(Action::SyncMasterCatalog),
        );
    }
    y += 62;

    if view.loading {
        panel(p, mx, y, mw, 104, 16);
        p.text(
            mx + 20,
            y + 18,
            24,
            "Recherche des promotions…",
            16.0,
            W::Semi,
            TXT,
        );
        p.text(
            mx + 20,
            y + 52,
            18,
            "Lecture du catalogue local vérifié",
            12.0,
            W::Reg,
            MUT,
        );
        return y + 124;
    }
    if let Some(error) = view.error {
        panel(p, mx, y, mw, 150, 16);
        p.text(
            mx + 20,
            y + 14,
            22,
            "Promotions indisponibles",
            16.0,
            W::Semi,
            AMBER,
        );
        p.paragraph(mx + 20, y + 44, mw - 40, 19, error, 12.0, W::Reg, MUT, 3);
        button(
            p,
            mx + mw - 144,
            y + 108,
            Some(124),
            "Réessayer",
            Some(Icon::Refresh),
            Btn::Secondary,
            PANEL,
            Some(Action::SyncMasterCatalog),
        );
        return y + 170;
    }
    if view.results.is_empty() {
        panel(p, mx, y, mw, 132, 18);
        p.text(
            mx + 20,
            y + 18,
            24,
            "Aucune promotion vérifiée actuellement",
            17.0,
            W::Semi,
            TXT,
        );
        p.paragraph(
            mx + 20,
            y + 54,
            mw - 40,
            19,
            "Les offres expirées ou dont la vérification date de plus de 48 heures sont masquées. Aucune réduction n'est estimée ou inventée.",
            12.5,
            W::Reg,
            MUT,
            3,
        );
        return y + 152;
    }

    let cols = lay.columns().min(if lay.compact() { 1 } else { 3 }).max(1);
    let gap = 14;
    let card_w = (mw - gap * (cols - 1)) / cols;
    let art_h = (card_w * 3 / 4).clamp(132, 210);
    let card_h = art_h + 174;
    let mut displayed = 0usize;
    for (game_index, game) in view.results.iter().enumerate() {
        for (promotion_index, promotion) in game.promotions.iter().enumerate() {
            let col = displayed as i32 % cols;
            let row = displayed as i32 / cols;
            let x = mx + col * (card_w + gap);
            let cy = y + row * (card_h + gap);
            panel(p, x, cy, card_w, card_h, 14);
            p.cover_or_placeholder(
                &game.amethys_id.to_string(),
                "",
                &game.name,
                x + 1,
                cy + 1,
                card_w - 2,
                art_h,
            );
            p.scrim(x + 1, cy + 1, card_w - 2, art_h, 0.48, 180);
            let discount = promotion_discount_label(
                promotion.current_price_minor,
                promotion.regular_price_minor,
            );
            chip(p, x + 12, cy + 12, &discount, (card_w - 24).min(88));
            p.paragraph(
                x + 14,
                cy + art_h + 9,
                card_w - 28,
                21,
                &game.name,
                14.0,
                W::Semi,
                TXT,
                2,
            );
            p.text_fit(
                x + 14,
                cy + art_h + 54,
                17,
                &format!(
                    "{} · vérifié {} · fin {}",
                    promotion.store,
                    promotion
                        .checked_at
                        .get(..10)
                        .unwrap_or(&promotion.checked_at),
                    promotion
                        .valid_until
                        .get(..10)
                        .unwrap_or(&promotion.valid_until)
                ),
                11.0,
                W::Med,
                MUT,
                card_w - 28,
            );
            let current =
                format_promotion_price(promotion.current_price_minor, &promotion.currency);
            let regular =
                format_promotion_price(promotion.regular_price_minor, &promotion.currency);
            p.text_fit(
                x + 14,
                cy + art_h + 82,
                20,
                &current,
                15.0,
                W::Semi,
                TXT,
                card_w - 28,
            );
            p.text_fit(
                x + 14,
                cy + art_h + 103,
                16,
                &format!("Au lieu de {regular}"),
                10.5,
                W::Reg,
                MUT,
                card_w - 28,
            );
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
            // The explicit CTA opens the source-verified offer directly; the
            // rest of the card still opens Amethys' product detail page.
            let offer_button_width = 116.min(card_w - 28);
            button(
                p,
                x + card_w - 14 - offer_button_width,
                cy + art_h + 126,
                Some(offer_button_width),
                "Voir l'offre",
                None,
                Btn::Secondary,
                PANEL,
                Some(Action::OpenCatalogPromotion(game_index, promotion_index)),
            );
            displayed += 1;
            if displayed >= 500 {
                break;
            }
        }
        if displayed >= 500 {
            break;
        }
    }
    let rows = (displayed as i32 + cols - 1) / cols;
    let mut bottom = y + rows * (card_h + gap) + 24;
    if view.results.len() >= view.result_limit && view.result_limit < 500 {
        let button_w = 184;
        let button_x = mx + (mw - button_w) / 2;
        if view.loading {
            button_disabled(p, button_x, bottom, "Chargement…", None);
        } else {
            button(
                p,
                button_x,
                bottom,
                Some(button_w),
                "Afficher plus",
                None,
                Btn::Secondary,
                PANEL,
                Some(Action::ShowMoreStore),
            );
        }
        bottom += 58;
    }
    bottom
}

pub fn store(p: &mut Painter, lay: &Layout, view: &StoreView<'_>) -> i32 {
    backdrop(p, lay);
    let (mx, mw) = (lay.mx, lay.mw);
    p.text(mx, 28, 42, "Boutique", 34.0, W::Disp, TXT);
    let status = store_status_label(
        view.loading,
        view.offline,
        view.catalog_version,
        view.game_count,
    );
    if !lay.compact() {
        p.text(mx, 72, 22, &status, 13.5, W::Reg, MUT);
    }

    // Two explicit storefront experiences: player-first recommendations and
    // a separate offers view. The latter stays honest until price data exists.
    let switch_w = 224;
    let switch_h = 34;
    let switch_x = mx + mw - switch_w;
    let switch_y = if lay.compact() { 72 } else { 30 };
    p.rrect(switch_x, switch_y, switch_w, switch_h, 10, PANEL_HI);
    let selected_x = switch_x + if view.promotions { switch_w / 2 } else { 0 };
    p.rrect(selected_x, switch_y, switch_w / 2, switch_h, 10, VIO);
    p.text(
        switch_x + 12,
        switch_y,
        switch_h,
        "Pour vous",
        12.5,
        W::Semi,
        if view.promotions { MUT } else { TXT },
    );
    p.text(
        switch_x + switch_w / 2 + 12,
        switch_y,
        switch_h,
        "Promotions",
        12.5,
        W::Semi,
        if view.promotions { TXT } else { MUT },
    );
    p.hit_with(
        switch_x,
        switch_y,
        switch_w / 2,
        switch_h,
        10,
        Action::SetStoreMode(false),
        false,
        Hover::Soft,
    );
    p.hit_with(
        switch_x + switch_w / 2,
        switch_y,
        switch_w / 2,
        switch_h,
        10,
        Action::SetStoreMode(true),
        false,
        Hover::Soft,
    );

    let mut y = switch_y + switch_h + 28;
    if view.promotions {
        return render_promotions(p, lay, view, y);
    }

    // The control must be painted on the first frame, not only after typing.
    // Keep its hit regions in the normal page hit list; incremental redraws
    // replace only these two regions while preserving the cached game cards.
    redraw_store_search(p, lay, view.query, view.focused);
    y = (STORE_SEARCH_Y + BTN_H + 14).max(y);

    if view.query.trim().is_empty() {
        if let Some(featured) = view.results.first() {
            let hero_h = if view.recommended {
                if lay.compact() {
                    238
                } else {
                    250
                }
            } else if lay.compact() {
                204
            } else {
                226
            };
            panel(p, mx, y, mw, hero_h, 20);
            let art_w = if lay.compact() { 116 } else { 164 };
            let art_x = mx + 14;
            let art_y = y + 14;
            p.cover_or_placeholder(
                &featured.amethys_id.to_string(),
                "",
                &featured.name,
                art_x,
                art_y,
                art_w,
                hero_h - 28,
            );
            p.scrim(art_x, art_y, art_w, hero_h - 28, 0.35, 170);
            let tx = art_x + art_w + 20;
            let tw = mw - art_w - 58;
            chip(
                p,
                tx,
                y + 22,
                if view.recommended {
                    "RECOMMANDÉ"
                } else {
                    "À EXPLORER"
                },
                tw.min(140),
            );
            p.paragraph(tx, y + 58, tw, 28, &featured.name, 23.0, W::Disp, TXT, 2);
            p.paragraph(
                tx,
                y + if view.recommended { 98 } else { 116 },
                tw,
                19,
                if view.recommended {
                    "Une suggestion issue des genres présents dans votre bibliothèque."
                } else {
                    "Explorez sa fiche, consultez les informations et retrouvez les boutiques officielles."
                },
                12.5,
                W::Reg,
                MUT,
                if view.recommended { 2 } else { 3 },
            );
            if view.recommended && !featured.genres.is_empty() {
                // Core places only the genres that actually contributed to this
                // recommendation's score in this response field.
                let genres = format!("Correspondances : {}", featured.genres.join(" · "));
                p.text_fit(tx, y + 148, 17, &genres, 11.0, W::Med, VIO_HI, tw);
            }
            let (cta_label, cta_icon) = if lay.compact() {
                ("Découvrir", None)
            } else {
                ("Découvrir le jeu", Some(Icon::Search))
            };
            let cta_width = button_width(p, cta_label, cta_icon);
            let cta_x = (tx + (tw - cta_width) / 2).clamp(mx + 12, mx + mw - 12 - cta_width);
            button(
                p,
                cta_x,
                y + hero_h - 54,
                Some(cta_width),
                cta_label,
                cta_icon,
                Btn::Primary,
                PANEL,
                Some(Action::SelectCatalogGame(featured.amethys_id)),
            );
            p.hit_with(
                mx,
                y,
                mw,
                hero_h,
                20,
                Action::SelectCatalogGame(featured.amethys_id),
                false,
                Hover::Card,
            );
            y += hero_h + 28;
        }
        let heading = if view.recommended && view.results.is_empty() {
            "Aucune recommandation pour le moment"
        } else if view.recommended {
            "Recommandés pour vous"
        } else {
            "À découvrir"
        };
        let subtitle = if view.recommended && view.results.is_empty() {
            "Aucune correspondance fiable avec les genres de votre bibliothèque"
        } else if view.recommended {
            "Sélection basée sur les jeux de votre bibliothèque"
        } else {
            "Une sélection du catalogue Amethys"
        };
        p.text(mx, y, 28, heading, 21.0, W::Semi, TXT);
        p.text(mx, y + 30, 20, subtitle, 12.5, W::Reg, MUT);
        if lay.compact() {
            // Keep the catalogue refresh reachable on narrow windows without
            // squeezing the section heading or overlapping the result grid.
            if view.loading {
                button_disabled(p, mx, y + 54, "Actualiser", Some(Icon::Refresh));
            } else {
                button(
                    p,
                    mx,
                    y + 54,
                    Some(132),
                    "Actualiser",
                    Some(Icon::Refresh),
                    Btn::Secondary,
                    PANEL,
                    Some(Action::SyncMasterCatalog),
                );
            }
            y += 108;
        } else {
            if view.loading {
                button_disabled(p, mx + mw - 140, y + 4, "Actualiser", Some(Icon::Refresh));
            } else {
                button(
                    p,
                    mx + mw - 140,
                    y + 4,
                    Some(140),
                    "Actualiser",
                    Some(Icon::Refresh),
                    Btn::Secondary,
                    PANEL,
                    Some(Action::SyncMasterCatalog),
                );
            }
            y += 62;
        }
    } else {
        p.text(mx, y, 28, "Résultats de recherche", 21.0, W::Semi, TXT);
        p.text(
            mx,
            y + 30,
            20,
            &plural(view.results.len(), "jeu affiché", "jeux affichés"),
            12.5,
            W::Reg,
            MUT,
        );
        y += 62;
    }

    // Genre filters operate on the complete cached index through Core, not
    // merely on the currently visible page. The same filters work offline.
    p.text(mx, y, 18, "Genres", 12.0, W::Semi, MUT);
    let mut genre_x = mx;
    let mut genre_y = y + 24;
    for (index, genre) in STORE_GENRE_FILTERS.iter().enumerate() {
        let width = p.width(genre, 13.0, W::Semi).round() as i32 + 32;
        if genre_x + width > mx + mw && genre_x > mx {
            genre_x = mx;
            genre_y += 42;
        }
        genre_x += pill(
            p,
            genre_x,
            genre_y,
            genre,
            None,
            view.genre_filter == index + 1,
            Action::SetStoreGenre(index + 1),
        ) + 8;
    }
    let all_width = pill(
        p,
        mx,
        genre_y + 42,
        "Tous",
        None,
        view.genre_filter == 0,
        Action::SetStoreGenre(0),
    );
    let sort_label = if view.sort_by_name {
        "A–Z"
    } else {
        "Pertinence"
    };
    let sort_width = button_width(p, sort_label, None);
    let has_active_filters = view.genre_filter != 0 || view.sort_by_name;
    let clear_width = if has_active_filters {
        button_width(p, "Effacer", None)
    } else {
        0
    };
    let controls_y = genre_y + 42;
    let required_width = all_width
        + sort_width
        + if has_active_filters {
            clear_width + 8
        } else {
            0
        }
        + 8;
    let sort_y = if mw < required_width {
        controls_y + 42
    } else {
        controls_y
    };
    if has_active_filters {
        button(
            p,
            mx + mw - sort_width - clear_width - 8,
            sort_y,
            Some(clear_width),
            "Effacer",
            None,
            Btn::Ghost,
            PANEL,
            Some(Action::ClearStoreFilters),
        );
    }
    button(
        p,
        mx + mw - sort_width,
        sort_y,
        Some(sort_width),
        sort_label,
        None,
        Btn::Secondary,
        PANEL,
        Some(Action::ToggleStoreSort),
    );
    y = sort_y + BTN_H + 16;

    if let Some(error) = view.error {
        let error_h = 150;
        panel(p, mx, y, mw, error_h, 16);
        p.text(
            mx + 20,
            y + 14,
            22,
            "Catalogue indisponible",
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
            "Réessayer",
            Some(Icon::Refresh),
            Btn::Secondary,
            PANEL,
            Some(Action::SyncMasterCatalog),
        );
        y += error_h + 16;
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

    let cols = lay.columns().min(if lay.compact() { 2 } else { 4 }).max(1);
    let gap = 14;
    let card_w = (mw - gap * (cols - 1)) / cols;
    // Game covers are portrait artwork (3:4), so the storefront uses the
    // same visual rhythm as a real PC game shop instead of stretched banners.
    let art_h = (card_w * 4 / 3).max(150);
    // Recommendation cards reserve a dedicated line for the matching
    // catalogue genres, making the personalization signal visible.
    let card_h = art_h + if view.recommended { 116 } else { 96 };
    let mut displayed = 0usize;
    for (index, game) in view.results.iter().enumerate() {
        if view.query.trim().is_empty() && index == 0 {
            continue;
        }
        let col = displayed as i32 % cols;
        let row = displayed as i32 / cols;
        let x = mx + col * (card_w + gap);
        let cy = y + row * (card_h + gap);
        panel(p, x, cy, card_w, card_h, 14);
        p.cover_or_placeholder(
            &game.amethys_id.to_string(),
            "",
            &game.name,
            x + 1,
            cy + 1,
            card_w - 2,
            art_h,
        );
        p.scrim(x + 1, cy + 1, card_w - 2, art_h, 0.42, 175);
        // Match the card's rounded frame and reveal its real panel surface at
        // the image corners rather than leaving square artwork underneath.
        p.round_corners(x + 1, cy + 1, card_w - 2, art_h, 14, PANEL);
        chip(p, x + 12, cy + 12, "PC", card_w - 24);
        p.paragraph(
            x + 14,
            cy + art_h + 10,
            card_w - 28,
            21,
            &game.name,
            14.0,
            W::Semi,
            TXT,
            2,
        );
        if view.recommended && !game.genres.is_empty() {
            let reasons = format!("Correspondances : {}", game.genres.join(" · "));
            p.text_fit(
                x + 14,
                cy + art_h + 56,
                16,
                &reasons,
                10.5,
                W::Med,
                VIO_HI,
                card_w - 28,
            );
        }
        p.text(
            x + 14,
            cy + card_h - 29,
            11,
            "Consulter la fiche produit",
            11.5,
            W::Med,
            VIO_HI,
        );
        p.icon(
            Icon::Info,
            x + card_w - 30,
            cy + card_h - 28,
            14,
            VIO_HI,
            PANEL,
        );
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
            button_disabled(p, button_x, y, "Chargement…", None);
        } else {
            button(
                p,
                button_x,
                y,
                Some(button_w),
                "Afficher plus",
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
            "Affichage limité à 500 jeux. Affinez votre recherche pour trouver un jeu précis.",
            12.0,
            W::Reg,
            MUT,
            mw,
        );
        y += 28;
    }
    y + 24
}

/// Dedicated product page for a game in the global store catalogue.
/// It deliberately does not use the local-installation detail view.
fn product_store_cta_label(has_store_records: bool, has_valid_url: bool) -> &'static str {
    if has_valid_url {
        "Retrouver le jeu"
    } else if has_store_records {
        "Aucun lien officiel disponible"
    } else {
        "Aucune boutique référencée"
    }
}

pub fn store_product(
    p: &mut Painter,
    lay: &Layout,
    detail: Option<&IpcCatalogGameDetail>,
    loading: bool,
    error: Option<&str>,
) -> i32 {
    backdrop(p, lay);
    let (mx, mw) = (lay.mx, lay.mw);
    button(
        p,
        mx,
        24,
        None,
        "Retour à la boutique",
        Some(Icon::Library),
        Btn::Secondary,
        PANEL,
        Some(Action::BackToStore),
    );
    let Some(detail) = detail else {
        let y = 88;
        panel(p, mx, y, mw, 150, 18);
        if loading {
            p.text(
                mx + 22,
                y + 22,
                26,
                "Chargement de la fiche produit…",
                19.0,
                W::Semi,
                TXT,
            );
            p.text(
                mx + 22,
                y + 62,
                20,
                "Récupération des informations du catalogue.",
                13.0,
                W::Reg,
                MUT,
            );
        } else {
            p.text(
                mx + 22,
                y + 22,
                26,
                "Fiche produit indisponible",
                19.0,
                W::Semi,
                TXT,
            );
            p.paragraph(
                mx + 22,
                y + 62,
                mw - 44,
                20,
                error.unwrap_or("Impossible de récupérer les informations de ce jeu."),
                13.0,
                W::Reg,
                MUT,
                3,
            );
        }
        return y + 180;
    };

    let compact = lay.compact();
    let hero_y = 88;
    let hero_h = if compact { 490 } else { 340 };
    panel(p, mx, hero_y, mw, hero_h, 20);
    let cover_w = if compact {
        mw - 32
    } else {
        (mw * 34 / 100).clamp(190, 280)
    };
    let cover_h = if compact { 190 } else { hero_h - 28 };
    let cover_x = mx + 14;
    let cover_y = hero_y + 14;
    p.cover_or_placeholder(
        &detail.amethys_id.to_string(),
        "",
        &detail.name,
        cover_x,
        cover_y,
        cover_w,
        cover_h,
    );
    p.scrim(cover_x, cover_y, cover_w, cover_h, 0.30, 170);

    let info_x = if compact {
        mx + 20
    } else {
        cover_x + cover_w + 24
    };
    let info_y = if compact {
        cover_y + cover_h + 18
    } else {
        hero_y + 26
    };
    let info_w = if compact { mw - 40 } else { mw - cover_w - 58 };
    chip(p, info_x, info_y, "FICHE PRODUIT", info_w.min(160));
    p.paragraph(
        info_x,
        info_y + 34,
        info_w,
        30,
        &detail.name,
        25.0,
        W::Disp,
        TXT,
        2,
    );
    let mut metadata_y = info_y + 96;
    for (label, value) in [
        ("Développeur", detail.developer.as_deref()),
        ("Éditeur", detail.publisher.as_deref()),
    ] {
        if let Some(value) = value.filter(|value| !value.trim().is_empty()) {
            p.text_fit(
                info_x,
                metadata_y,
                20,
                &format!("{label} : {value}"),
                12.0,
                W::Med,
                MUT,
                info_w,
            );
            metadata_y += 22;
        }
    }
    let release = detail
        .release_date
        .as_deref()
        .unwrap_or("Date de sortie non renseignée");
    p.text_fit(
        info_x,
        metadata_y,
        22,
        release,
        13.0,
        W::Med,
        MUT,
        info_w,
    );
    metadata_y += 26;
    if !detail.genres.is_empty() {
        let genres = detail
            .genres
            .iter()
            .take(4)
            .cloned()
            .collect::<Vec<_>>()
            .join(" · ");
        p.text_fit(
            info_x,
            metadata_y,
            22,
            &genres,
            12.5,
            W::Med,
            VIO_HI,
            info_w,
        );
    }
    let first_store_action = detail
        .stores
        .iter()
        .position(|store| store.url.is_some())
        .map(Action::OpenCatalogStore);
    let store_label =
        product_store_cta_label(!detail.stores.is_empty(), first_store_action.is_some());
    let store_button_y = if compact {
        hero_y + hero_h - 54
    } else {
        hero_y + hero_h - 58
    };
    if let Some(action) = first_store_action {
        button(
            p,
            info_x,
            store_button_y,
            None,
            store_label,
            Some(Icon::Folder),
            Btn::Primary,
            PANEL,
            Some(action),
        );
    } else {
        button_disabled(p, info_x, store_button_y, store_label, Some(Icon::Folder));
    }

    let mut y = hero_y + hero_h + 24;
    if let Some(summary) = detail
        .summary
        .as_deref()
        .filter(|summary| !summary.trim().is_empty())
    {
        let desc_h = (p.paragraph_height(mw - 48, 22, summary, 13.5, W::Reg, 16) + 74).max(130);
        panel(p, mx, y, mw, desc_h, 18);
        p.text(mx + 24, y + 18, 24, "À propos du jeu", 17.0, W::Semi, TXT);
        p.paragraph(
            mx + 24,
            y + 54,
            mw - 48,
            22,
            summary,
            13.5,
            W::Reg,
            SOFT,
            16,
        );
        y += desc_h + 18;
    }
    if !detail.promotions.is_empty() {
        // The catalogue validates a maximum of 64 offers per game. Show the
        // complete verified set instead of silently hiding offers after row 8.
        let promotion_rows = detail.promotions.len().min(64);
        let promotion_h = 72 + promotion_rows as i32 * 58;
        panel(p, mx, y, mw, promotion_h, 18);
        p.text(
            mx + 24,
            y + 16,
            24,
            "Promotions vérifiées",
            17.0,
            W::Semi,
            TXT,
        );
        for (index, promotion) in detail.promotions.iter().take(promotion_rows).enumerate() {
            let py = y + 54 + index as i32 * 58;
            if index > 0 {
                p.fill(mx + 24, py - 8, mw - 48, 1, LINE);
            }
            let discount = promotion_discount_label(
                promotion.current_price_minor,
                promotion.regular_price_minor,
            );
            let current =
                format_promotion_price(promotion.current_price_minor, &promotion.currency);
            let regular =
                format_promotion_price(promotion.regular_price_minor, &promotion.currency);
            p.text(
                mx + 24,
                py,
                20,
                &format!("{} · {discount}", promotion.store),
                12.5,
                W::Semi,
                GREEN,
            );
            p.text_fit(
                mx + 24,
                py + 23,
                18,
                &format!(
                    "{current} au lieu de {regular} · jusqu'au {} · vérifié {}",
                    promotion
                        .valid_until
                        .get(..10)
                        .unwrap_or(&promotion.valid_until),
                    promotion
                        .checked_at
                        .get(..10)
                        .unwrap_or(&promotion.checked_at)
                ),
                11.5,
                W::Med,
                TXT,
                mw - 48,
            );
            // Promotion URLs are validated by the catalogue independently of
            // optional store listings. Open the offer's own source URL directly.
            p.hit_with(
                mx + 12,
                py - 4,
                mw - 24,
                52,
                8,
                Action::OpenCatalogDetailPromotion(index),
                false,
                Hover::Soft,
            );
        }
        y += promotion_h + 18;
    }

    // All validated store identities (maximum 64 per game) remain reachable.
    let store_rows = detail.stores.len().min(64);
    let store_panel_h = 70 + store_rows as i32 * 58;
    panel(p, mx, y, mw, store_panel_h, 18);
    p.text(mx + 24, y + 18, 24, "Disponible sur", 17.0, W::Semi, TXT);
    if detail.stores.is_empty() {
        p.text(
            mx + 24,
            y + 52,
            20,
            "Aucune boutique officielle n’est renseignée pour ce jeu.",
            12.5,
            W::Reg,
            MUT,
        );
    } else {
        for (index, store) in detail.stores.iter().take(store_rows).enumerate() {
            let sy = y + 54 + index as i32 * 58;
            if index > 0 {
                p.fill(mx + 24, sy - 8, mw - 48, 1, LINE);
            }
            let label = store.name.as_deref().unwrap_or(&store.store);
            p.text(mx + 24, sy, 20, label, 13.0, W::Semi, TXT);
            p.text_fit(
                mx + 24,
                sy + 23,
                18,
                store.url.as_deref().unwrap_or("Lien officiel indisponible"),
                11.5,
                W::Reg,
                if store.url.is_some() { VIO_HI } else { MUT },
                mw - 48,
            );
            if store.url.is_some() {
                p.hit_with(
                    mx + 12,
                    sy - 4,
                    mw - 24,
                    48,
                    8,
                    Action::OpenCatalogStore(index),
                    false,
                    Hover::Soft,
                );
            }
        }
    }
    y += 88 + store_rows as i32 * 58;
    let source_rows = detail.source_ids.len().min(6);
    let source_panel_h = 82 + source_rows as i32 * 24;
    panel(p, mx, y, mw, source_panel_h, 16);
    p.text(
        mx + 22,
        y + 14,
        20,
        "Identités du catalogue",
        13.0,
        W::Semi,
        TXT,
    );
    p.text(
        mx + 22,
        y + 40,
        18,
        &format!("Amethys ID · {}", detail.amethys_id),
        11.5,
        W::Semi,
        VIO_HI,
    );
    if source_rows == 0 {
        p.text(
            mx + 22,
            y + 60,
            18,
            "Aucun identifiant externe renseigné.",
            11.5,
            W::Reg,
            MUT,
        );
    } else {
        for (index, identity) in detail.source_ids.iter().take(source_rows).enumerate() {
            let row_y = y + 62 + index as i32 * 24;
            let source = p.ellipsize(&identity.source, 11.5, W::Semi, (mw / 3).max(80));
            p.text(mx + 22, row_y, 18, &source, 11.5, W::Semi, SOFT);
            p.text_fit(
                mx + 22 + (mw / 3).max(80),
                row_y,
                18,
                &identity.external_id,
                11.5,
                W::Reg,
                MUT,
                mw - (mw / 3).max(80) - 44,
            );
        }
        if detail.source_ids.len() > source_rows {
            p.text(
                mx + 22,
                y + source_panel_h - 20,
                16,
                &format!(
                    "+ {} autres identités",
                    detail.source_ids.len() - source_rows
                ),
                10.5,
                W::Reg,
                MUT,
            );
        }
    }
    y + source_panel_h + 20
}

// ---------------------------------------------------------------- settings
/// Widest the settings content column gets, so controls stay close to labels.
const SETTINGS_CONTENT_MAX_W: i32 = 860;
const SETTINGS_NAV_W: i32 = 212;
const SETTINGS_NAV_STEP: i32 = 44;

/// A planned preference: listed for information, never interactive.
type Upcoming = (&'static str, &'static str);

struct SettingsCategory {
    title: &'static str,
    nav_label: &'static str,
    description: &'static str,
    icon: Icon,
    upcoming: [Upcoming; 3],
}

const SETTINGS_CATEGORIES: [SettingsCategory; 8] = [
    SettingsCategory {
        title: "Général",
        nav_label: "Général",
        description: "Démarrage et comportement général du launcher.",
        icon: Icon::Sliders,
        upcoming: [
            (
                "Langue de l'interface",
                "Choisir la langue d'affichage du launcher.",
            ),
            (
                "Démarrage avec Windows",
                "Lancer Amethys à l'ouverture de session.",
            ),
            (
                "Comportement à la fermeture",
                "Réduire dans la zone de notification ou quitter.",
            ),
        ],
    },
    SettingsCategory {
        title: "Apparence",
        nav_label: "Apparence",
        description: "Thème, couleurs, interface et accessibilité.",
        icon: Icon::Contrast,
        upcoming: [
            (
                "Thème clair et synchronisation système",
                "Seul le thème sombre est disponible pour le moment.",
            ),
            (
                "Densité de l'interface",
                "Choisir un espacement compact ou confortable.",
            ),
            (
                "Taille du texte",
                "Ajuster la taille des textes dans le launcher.",
            ),
        ],
    },
    SettingsCategory {
        title: "Jeux",
        nav_label: "Jeux & biblio.",
        description: "Lancement des jeux et organisation de la bibliothèque.",
        icon: Icon::Library,
        upcoming: [
            (
                "Détection automatique",
                "Planifier la recherche de nouveaux jeux installés.",
            ),
            (
                "Dossiers de jeux",
                "Gérer les emplacements analysés par Amethys.",
            ),
            (
                "Options de lancement",
                "Définir des arguments et préférences par jeu.",
            ),
        ],
    },
    SettingsCategory {
        title: "Boutique",
        nav_label: "Boutique",
        description: "Région du catalogue, filtres et recommandations.",
        icon: Icon::Bag,
        upcoming: [
            (
                "Pays et région",
                "Adapter le catalogue et les contenus à ta région.",
            ),
            (
                "Devise d'affichage",
                "Choisir la devise utilisée pour les prix.",
            ),
            (
                "Préférences de découverte",
                "Personnaliser les genres et recommandations.",
            ),
        ],
    },
    SettingsCategory {
        title: "Comptes",
        nav_label: "Comptes",
        description: "Connexions et intégrations avec les plateformes.",
        icon: Icon::User,
        upcoming: [
            (
                "Comptes connectés",
                "Consulter et gérer les plateformes associées.",
            ),
            (
                "Connexion automatique",
                "Définir les plateformes à connecter au démarrage.",
            ),
            (
                "Autorisations",
                "Gérer les accès accordés aux services externes.",
            ),
        ],
    },
    SettingsCategory {
        title: "Notifications",
        nav_label: "Notifications",
        description: "Alertes, sons et mises à jour du launcher.",
        icon: Icon::Bell,
        upcoming: [
            (
                "Alertes de bibliothèque",
                "Être averti lorsqu'un jeu est détecté.",
            ),
            (
                "Mises à jour automatiques",
                "Définir quand Amethys recherche ses mises à jour.",
            ),
            (
                "Canal de mise à jour",
                "Stable, bêta ou versions de développement.",
            ),
        ],
    },
    SettingsCategory {
        title: "Sécurité",
        nav_label: "Sécurité & réseau",
        description: "Confidentialité, autorisations et paramètres réseau.",
        icon: Icon::Shield,
        upcoming: [
            (
                "Données de diagnostic",
                "Choisir les données techniques partagées.",
            ),
            (
                "Connexion réseau",
                "Configurer le proxy et les préférences de connexion.",
            ),
            (
                "Protection des comptes",
                "Gérer les autorisations et les sessions.",
            ),
        ],
    },
    SettingsCategory {
        title: "Stockage",
        nav_label: "Stockage & aide",
        description: "Caches, données locales, journaux et dépannage.",
        icon: Icon::Database,
        upcoming: [
            (
                "Emplacement des caches",
                "Choisir où conserver les données temporaires.",
            ),
            (
                "Gestion de l'espace",
                "Consulter et nettoyer les données locales.",
            ),
            (
                "Journaux et diagnostic",
                "Consulter les rapports utiles au dépannage.",
            ),
        ],
    },
];

/// Number of settings categories, used to clamp the selected one.
pub const SETTINGS_CATEGORY_COUNT: usize = SETTINGS_CATEGORIES.len();

fn settings_category_index(index: usize) -> usize {
    index.min(SETTINGS_CATEGORY_COUNT - 1)
}

pub struct SettingsView {
    pub selected_category: usize,
    pub library_sort: usize,
    pub startup_page: usize,
    pub close_after_launch: bool,
    pub confirm_before_remove: bool,
    pub notifications_enabled: bool,
    pub accent_color: u32,
    pub accent_hex: String,
    pub accent_hex_focused: bool,
    pub custom_colors: [u32; 8],
    pub custom_color_count: usize,
    pub reduced_motion: bool,
}

/// The control shown by one working preference.
enum SettingControl {
    Switch(bool, Action),
    Choice([(&'static str, Action); 2], usize),
    AccentPicker(u32, String, bool, [u32; 8], usize),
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
                title: "Page au démarrage",
                description: "Choisis la page ouverte au lancement d'Amethys.",
                control: SettingControl::Choice(
                    [
                        ("Bibliothèque", Action::SetStartupPage(0)),
                        ("Boutique", Action::SetStartupPage(1)),
                    ],
                    view.startup_page,
                ),
            },
            SettingRow {
                title: "Après le lancement d'un jeu",
                description: "Fermer automatiquement Amethys lorsque le jeu démarre.",
                control: SettingControl::Switch(
                    view.close_after_launch,
                    Action::ToggleCloseAfterLaunch,
                ),
            },
        ],
        1 => vec![
            SettingRow {
                title: "Couleur d'accentuation",
                description:
                    "Choisis une teinte dans la palette ou saisis une couleur personnalisée.",
                control: SettingControl::AccentPicker(
                    view.accent_color,
                    view.accent_hex.clone(),
                    view.accent_hex_focused,
                    view.custom_colors,
                    view.custom_color_count,
                ),
            },
            SettingRow {
                title: "Animations",
                description: "Désactiver les transitions et effets animés de survol.",
                control: SettingControl::Switch(view.reduced_motion, Action::ToggleReducedMotion),
            },
        ],
        2 => vec![
            SettingRow {
                title: "Tri par défaut",
                description: "Ordre utilisé dans la bibliothèque.",
                control: SettingControl::Choice(
                    [
                        ("Nom", Action::SetLibrarySort(0)),
                        ("Plateforme", Action::SetLibrarySort(1)),
                    ],
                    view.library_sort,
                ),
            },
            SettingRow {
                title: "Confirmation avant retrait",
                description: "Demander une confirmation avant de retirer un jeu.",
                control: SettingControl::Switch(
                    view.confirm_before_remove,
                    Action::ToggleConfirmBeforeRemove,
                ),
            },
        ],
        5 => vec![SettingRow {
            title: "Notifications dans le launcher",
            description: "Afficher les confirmations. Les erreurs restent toujours visibles.",
            control: SettingControl::Switch(
                view.notifications_enabled,
                Action::ToggleNotifications,
            ),
        }],
        _ => Vec::new(),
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

/// All working preferences of a category in a single card. Returns its height.
fn settings_card(p: &mut Painter, x: i32, y: i32, w: i32, rows: Vec<SettingRow>) -> i32 {
    // On narrow cards the control moves under the text.
    let stacked = w < 560;
    let heights: Vec<i32> = rows
        .iter()
        .map(|row| match (stacked, &row.control) {
            (_, SettingControl::AccentPicker(..)) => {
                if w >= 680 {
                    500
                } else {
                    920
                }
            }
            (false, _) => 76,
            (true, SettingControl::Switch(..)) => 124,
            (true, SettingControl::Choice(..)) => 140,
        })
        .collect();
    let total: i32 = heights.iter().sum();
    panel(p, x, y, w, total, 16);
    let mut ry = y;
    for (index, (row, h)) in rows.into_iter().zip(heights).enumerate() {
        if index > 0 {
            row_separator(p, x, ry, w);
        }
        let control_w = match row.control {
            SettingControl::Switch(..) => 44,
            SettingControl::Choice(..) => 252.min(w - 36),
            SettingControl::AccentPicker(..) => 164.min(w - 36),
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
                let (hue, saturation, brightness) = rgb_to_hsv(active);
                let px = x + 18;
                let py = ry + 72;
                let wide = w >= 680;
                let plane_w = if wide {
                    300.min(w - 390)
                } else {
                    (w - 36).max(1)
                };
                let plane_h = 128;
                p.rrect(
                    px,
                    py,
                    plane_w,
                    plane_h,
                    8,
                    color_from_rgb(hsv_to_rgb(hue, 1.0, 1.0)),
                );
                // Saturation runs from white (left) to pure hue (right).
                p.gradient(
                    px,
                    py,
                    plane_w,
                    plane_h,
                    90.0,
                    &[(0.0, Color::WHITE), (1.0, Color::rgba(255, 255, 255, 0))],
                );
                // Value runs from full brightness (top) to black (bottom).
                p.gradient(
                    px,
                    py,
                    plane_w,
                    plane_h,
                    180.0,
                    &[(0.0, Color::rgba(0, 0, 0, 0)), (1.0, Color::BLACK)],
                );
                p.rrect_line(px, py, plane_w, plane_h, 8, alpha(Color::WHITE, 180));
                let mx = px + (saturation * (plane_w - 1) as f32).round() as i32;
                let my = py + ((1.0 - brightness) * (plane_h - 1) as f32).round() as i32;
                p.circle(mx, my, 7, Color::BLACK);
                p.circle(mx, my, 5, Color::WHITE);
                p.hit_with(
                    px,
                    py,
                    plane_w,
                    plane_h,
                    8,
                    Action::AccentSvPicker,
                    false,
                    Hover::Soft,
                );

                let hy = py + plane_h + 12;
                let hue_stops = [
                    (0.0, color_from_rgb(hsv_to_rgb(0.0, 1.0, 1.0))),
                    (0.1667, color_from_rgb(hsv_to_rgb(60.0, 1.0, 1.0))),
                    (0.3333, color_from_rgb(hsv_to_rgb(120.0, 1.0, 1.0))),
                    (0.5, color_from_rgb(hsv_to_rgb(180.0, 1.0, 1.0))),
                    (0.6667, color_from_rgb(hsv_to_rgb(240.0, 1.0, 1.0))),
                    (0.8333, color_from_rgb(hsv_to_rgb(300.0, 1.0, 1.0))),
                    (1.0, color_from_rgb(hsv_to_rgb(360.0, 1.0, 1.0))),
                ];
                // The hue strip is horizontal: 90° maps its stops left-to-right.
                p.gradient(px, hy, plane_w, 14, 90.0, &hue_stops);
                p.rrect_line(px, hy, plane_w, 14, 7, alpha(Color::WHITE, 150));
                let hm = px + (hue / 360.0 * (plane_w - 1) as f32).round() as i32;
                p.rrect_line(hm - 3, hy - 3, 6, 20, 3, Color::WHITE);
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

                let vx = if wide { px + plane_w + 24 } else { px };
                let vy = if wide { py - 2 } else { hy + 30 };
                let values = [
                    ("H", format!("{:.0}°", hue), 0_u8, 5_i16),
                    ("S", format!("{:.0}%", saturation * 100.0), 1, 5),
                    ("V", format!("{:.0}%", brightness * 100.0), 2, 5),
                    ("R", ((active >> 16) & 255).to_string(), 3, 8),
                    ("G", ((active >> 8) & 255).to_string(), 4, 8),
                    ("B", (active & 255).to_string(), 5, 8),
                ];
                for (index, (label, shown, component, step)) in values.iter().enumerate() {
                    let yy = vy + index as i32 * 27;
                    p.text(vx, yy, 24, label, 11.5, W::Semi, MUT);
                    p.text(vx + 22, yy, 24, shown, 11.5, W::Semi, TXT);
                    let bx = vx + 84;
                    p.rrect(bx, yy + 2, 22, 20, 6, PANEL_HI);
                    p.text_center(bx, 22, yy + 1, 21, "−", 13.0, W::Semi, SOFT);
                    p.hit_with(
                        bx,
                        yy + 2,
                        22,
                        20,
                        6,
                        Action::AdjustAccentComponent(*component, -*step),
                        false,
                        Hover::Soft,
                    );
                    p.rrect(bx + 26, yy + 2, 22, 20, 6, PANEL_HI);
                    p.text_center(bx + 26, 22, yy + 1, 21, "+", 13.0, W::Semi, SOFT);
                    p.hit_with(
                        bx + 26,
                        yy + 2,
                        22,
                        20,
                        6,
                        Action::AdjustAccentComponent(*component, *step),
                        false,
                        Hover::Soft,
                    );
                }

                let lower = if wide { hy + 32 } else { vy + 6 * 27 + 6 };
                p.text(px, lower, 18, "HEX", 10.5, W::Semi, FAINT);
                let hx = px + 34;
                p.rrect(hx, lower - 4, 142, 32, 8, PANEL_HI);
                p.rrect_line(
                    hx,
                    lower - 4,
                    142,
                    32,
                    8,
                    if focused {
                        VIO
                    } else {
                        alpha(Color::WHITE, 28)
                    },
                );
                let active_swatch = p.accent_color();
                p.rrect(hx + 7, lower + 2, 20, 20, 5, active_swatch);
                p.text(
                    hx + 34,
                    lower - 4,
                    32,
                    &format!("#{}", value.trim_start_matches('#')),
                    11.5,
                    W::Semi,
                    TXT,
                );
                p.hit_with(
                    hx,
                    lower - 4,
                    142,
                    32,
                    8,
                    Action::FocusAccentHex,
                    false,
                    Hover::Soft,
                );
                let save_x = if wide { hx + 150 } else { hx };
                let save_y = if wide { lower - 4 } else { lower + 34 };
                p.rrect(save_x, save_y, 112, 32, 8, ACT);
                p.text_center(
                    save_x,
                    112,
                    save_y,
                    32,
                    "Enregistrer",
                    10.5,
                    W::Semi,
                    VIO_HI,
                );
                p.hit_with(
                    save_x,
                    save_y,
                    112,
                    32,
                    8,
                    Action::SaveAccentColor,
                    false,
                    Hover::Glow,
                );

                // Keep saved swatches beside the picker on wide cards. On narrow
                // windows they move below the controls to avoid clipping.
                let custom_x = if wide { vx } else { px };
                let custom_y = if wide {
                    vy + 6 * 27 + 12
                } else {
                    lower + 72
                };
                p.text(
                    custom_x,
                    custom_y,
                    16,
                    "COULEURS ENREGISTRÉES",
                    9.5,
                    W::Semi,
                    FAINT,
                );
                let custom_columns = if wide { 3 } else { ((w - 36 + 8) / 36).clamp(1, 8) };
                for (index, color) in custom_colors.iter().copied().enumerate() {
                    let sx = custom_x + (index as i32 % custom_columns) * 30;
                    let sy = custom_y + 20 + (index as i32 / custom_columns) * 30;
                    if index < custom_count.min(8) {
                        let swatch =
                            Color::rgb((color >> 16) as u8, (color >> 8) as u8, color as u8);
                        p.rrect(sx, sy, 24, 24, 6, swatch);
                        p.rrect_line(sx, sy, 24, 24, 6, alpha(Color::WHITE, 120));
                        if color == active {
                            p.rrect_line(sx - 2, sy - 2, 28, 28, 8, Color::WHITE);
                        }
                        p.hit_with(
                            sx,
                            sy,
                            24,
                            24,
                            6,
                            Action::SetAccentColor(color),
                            false,
                            Hover::Glow,
                        );
                    } else {
                        p.rrect_line(sx, sy, 24, 24, 6, alpha(Color::WHITE, 35));
                    }
                }
            }
            SettingControl::Choice(options, active) => {
                let (cx, cy) = if stacked {
                    (x + 18, ry + h - 54)
                } else {
                    (x + w - 20 - control_w, ry + 18)
                };
                choice_control(p, cx, cy, control_w, options, active);
            }
        }
        ry += h;
    }
    total
}

/// Planned preferences in one quiet card without any hit region.
fn upcoming_card(p: &mut Painter, x: i32, y: i32, w: i32, items: &[Upcoming]) -> i32 {
    let stacked = w < 470;
    let row_h = if stacked { 104 } else { 64 };
    let total = row_h * items.len() as i32;
    panel(p, x, y, w, total, 16);
    for (index, (title, description)) in items.iter().enumerate() {
        let ry = y + index as i32 * row_h;
        if index > 0 {
            row_separator(p, x, ry, w);
        }
        let text_w = if stacked { w - 36 } else { w - 134 };
        p.text_fit(x + 20, ry + 11, 22, title, 13.0, W::Semi, SOFT, text_w);
        p.paragraph(
            x + 20,
            ry + 35,
            text_w,
            17,
            description,
            11.5,
            W::Reg,
            FAINT,
            if stacked { 2 } else { 1 },
        );
        let (bx, by) = if stacked {
            (x + 20, ry + 74)
        } else {
            (x + w - 84, ry + 20)
        };
        p.rrect_line(bx, by, 64, 24, 12, alpha(Color::WHITE, 30));
        p.text_center(bx, 64, by, 24, "Bientôt", 11.0, W::Semi, MUT);
    }
    total
}

/// Title, working preferences, planned ones and footer. Returns the bottom edge.
fn settings_content(p: &mut Painter, x: i32, y: i32, w: i32, view: &SettingsView) -> i32 {
    let selected = settings_category_index(view.selected_category);
    let category = &SETTINGS_CATEGORIES[selected];
    p.text_fit(x, y, 28, category.title, 21.0, W::Semi, TXT, w);
    p.paragraph(x, y + 32, w, 18, category.description, 12.5, W::Reg, MUT, 2);
    let mut cy = y + 76;

    let rows = setting_rows(selected, view);
    if !rows.is_empty() {
        cy += settings_heading(p, x, cy, "PRÉFÉRENCES");
        cy += settings_card(p, x, cy, w, rows) + 20;
    }
    cy += settings_heading(p, x, cy, "BIENTÔT DISPONIBLE");
    cy += upcoming_card(p, x, cy, w, &category.upcoming) + 18;

    p.icon(Icon::Gem, x + 4, cy + 2, 16, FAINT, BG);
    let version = format!(
        "Amethys Launcher {} · développement",
        env!("CARGO_PKG_VERSION")
    );
    p.text_fit(x + 30, cy, 20, &version, 11.5, W::Med, FAINT, w - 30);
    p.paragraph(
        x + 30,
        cy + 22,
        w - 30,
        17,
        "Les préférences sont enregistrées sur cet appareil.",
        11.0,
        W::Reg,
        FAINT,
        2,
    );
    cy + 62
}

pub fn settings(p: &mut Painter, lay: &Layout, view: &SettingsView) -> i32 {
    backdrop(p, lay);
    let (mx, mw) = (lay.mx, lay.mw);
    let selected = settings_category_index(view.selected_category);

    p.text(mx, 28, 42, "Paramètres", 34.0, W::Disp, TXT);
    p.text_fit(
        mx,
        72,
        22,
        "Configure Amethys selon tes préférences",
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
        let content_w = (mw - SETTINGS_NAV_W - gap).min(SETTINGS_CONTENT_MAX_W);
        let bottom = settings_content(p, mx + SETTINGS_NAV_W + gap, y, content_w, view);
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
    settings_content(p, mx, y + nav_h + GAP, mw.min(SETTINGS_CONTENT_MAX_W), view)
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
        "Retirer cette installation ?",
        17.0,
        W::Semi,
        TXT,
        mw - 108,
    );
    let name = p.ellipsize(game_name, 13.5, W::Med, mw - 108);
    p.text(mx + 84, my + 50, 20, &name, 13.5, W::Med, VIO_HI);
    p.paragraph(mx + 24, my + 88, mw - 48, 20,
        "Seul cet emplacement secondaire sera retiré de la bibliothèque. Les fichiers du jeu resteront sur le disque.",
        13.0, W::Reg, MUT, 4);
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
            "Retirer",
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
            "Annuler",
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
        let rw = button_width(p, "Retirer", Some(Icon::Trash)) + 8;
        let cancel_w = 120;
        let confirm = button(
            p,
            mx + mw - 24 - rw,
            by,
            Some(rw),
            "Retirer",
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
            "Annuler",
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
        "Retirer de la bibliothèque ?",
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
        "Seule l'entrée Amethys est retirée. Les fichiers du jeu sur le disque ne sont pas supprimés.",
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
            "Retirer",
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
            "Annuler",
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
        let rw = button_width(p, "Retirer", Some(Icon::Trash)) + 8;
        let cancel_w = 120;
        let confirm = button(
            p,
            mx + mw - 24 - rw,
            by,
            Some(rw),
            "Retirer",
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
            "Annuler",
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
    fn settings_exposes_eight_compact_categories() {
        assert_eq!(SETTINGS_CATEGORIES.len(), 8);
        assert_eq!(settings_category_index(0), 0);
        assert_eq!(settings_category_index(7), 7);
        assert_eq!(settings_category_index(99), 7);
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
        assert_eq!(
            product_store_cta_label(false, false),
            "Aucune boutique référencée"
        );
        assert_eq!(
            product_store_cta_label(true, false),
            "Aucun lien officiel disponible"
        );
        assert_eq!(product_store_cta_label(true, true), "Retrouver le jeu");
    }

    #[test]
    fn promotion_discount_rounds_safely_without_integer_overflow() {
        assert_eq!(promotion_discount_percent(750, 1_000), 25);
        assert_eq!(promotion_discount_percent(995, 1_000), 1);
        assert_eq!(promotion_discount_percent(0, 1_000), 100);
        assert_eq!(promotion_discount_percent(0, u64::MAX), 100);
        assert_eq!(promotion_discount_percent(1_000, 1_000), 0);
        assert_eq!(promotion_discount_percent(1_500, 1_000), 0);
        assert_eq!(promotion_discount_percent(0, 0), 0);
        assert_eq!(format_promotion_price(12_345, "CLF"), "1,2345 CLF");
    }

    #[test]
    fn tiny_verified_promotions_never_display_a_misleading_zero_percent_discount() {
        assert_eq!(promotion_discount_label(750, 1_000), "-25%");
        assert_eq!(promotion_discount_label(9_999, 10_000), "OFFRE");
        assert_eq!(promotion_discount_label(1_000, 1_000), "OFFRE");
    }

    #[test]
    fn promotion_discount_label_is_shared_by_grid_and_product_details() {
        let cases = [
            (750, 1_000, "-25%"),
            (9_999, 10_000, "OFFRE"),
            (1_000, 1_000, "OFFRE"),
            (1_500, 1_000, "OFFRE"),
        ];
        for (current, regular, expected) in cases {
            assert_eq!(promotion_discount_label(current, regular), expected);
        }
    }

    #[test]
    fn promotion_prices_format_zero_two_three_and_four_decimal_currencies() {
        assert_eq!(format_promotion_price(1_234, "EUR"), "12,34 EUR");
        assert_eq!(format_promotion_price(1_234, "JPY"), "1234 JPY");
        assert_eq!(format_promotion_price(1_234, "UYI"), "1234 UYI");
        assert_eq!(format_promotion_price(12_345, "KWD"), "12,345 KWD");
        assert_eq!(format_promotion_price(12_345, "CLF"), "1,2345 CLF");
        assert_eq!(format_promotion_price(12_345, "UYW"), "1,2345 UYW");
        // Unknown codes retain the safe two-decimal fallback.
        assert_eq!(format_promotion_price(1_234, "XXX"), "12,34 XXX");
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

    #[test]
    fn store_status_label_explains_loading_online_and_offline_cache_states() {
        assert_eq!(
            store_status_label(true, true, Some("v3"), Some(100)),
            "Mise à jour de la boutique…",
        );
        assert_eq!(
            store_status_label(false, true, Some("v3"), Some(100)),
            "Catalogue local hors ligne · version v3 · 100 jeux",
        );
        assert_eq!(
            store_status_label(false, true, None, None),
            "Catalogue local hors ligne",
        );
        assert_eq!(
            store_status_label(false, false, Some("v3"), Some(100)),
            "Découvrez des jeux PC · Catalogue v3 · 100 jeux",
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
            (
                "Aucun jeu dans ce genre",
                "Essayez un autre genre ou utilisez « Effacer » pour retirer les filtres.",
            ),
        );
    }

    #[test]
    fn store_empty_state_prioritizes_search_and_recommendation_context() {
        assert_eq!(
            store_empty_state_labels("  hollow knight  ", false, 1).0,
            "Aucun jeu trouvé",
        );
        assert_eq!(
            store_empty_state_labels("  hollow knight  ", true, 0).0,
            "Aucun jeu trouvé",
            "an active search must take precedence over a stale recommendation flag",
        );
        assert_eq!(
            store_empty_state_labels("", true, 1).0,
            "Aucun jeu dans ce genre",
            "an explicit genre filter must take precedence over recommendation context",
        );
        assert_eq!(
            store_empty_state_labels("", true, 0).0,
            "Aucune recommandation personnalisée",
        );
        assert_eq!(
            store_empty_state_labels("", false, 0).0,
            "Le catalogue est prêt à explorer",
        );
    }

    #[test]
    fn plural_follows_french_rules() {
        assert_eq!(plural(0, "jeu", "jeux"), "0 jeu");
        assert_eq!(plural(1, "jeu", "jeux"), "1 jeu");
        assert_eq!(plural(2, "jeu", "jeux"), "2 jeux");
    }
}
