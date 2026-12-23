//! Painting layer on top of GhostEngine's CPU primitives.
//! Only functions that GhostEngine exports are used here: no second renderer.
//!
//! This module owns the visual language of Amethys: colour tokens, the icon
//! set, shadows, gradients, text helpers and the hit regions that make a drawn
//! page interactive.

use crate::covers::CoverStore;
use ghostengine::rasterizer::fill_rect;
use ghostengine::{
    apply_gaussian_blur, draw_mipmapped_texture_clipped, draw_text, draw_texture_region_clipped,
    fill_circle_aa, fill_polygon_aa, fill_rect_linear_gradient_parallel,
    fill_rect_radial_gradient_parallel, Color, EffectScratch, FontFace, Framebuffer, Gradient,
    GradientStop, Point, Rect, TextureFilter, Vector,
};

// ---------------------------------------------------------------- colour tokens
/// Window background, the deepest layer.
pub const BG: Color = Color::rgb(0x0B, 0x0A, 0x11);
/// Sidebar surface.
pub const SIDE: Color = Color::rgb(0x0E, 0x0C, 0x15);
/// Cards and panels.
pub const PANEL: Color = Color::rgb(0x15, 0x12, 0x1E);
/// Elevated surface (inputs, raised rows).
pub const PANEL_HI: Color = Color::rgb(0x1D, 0x19, 0x29);
/// Hairline borders.
pub const LINE: Color = Color::rgb(0x27, 0x22, 0x36);
pub const TXT: Color = Color::rgb(0xF3, 0xF0, 0xFA);
pub const SOFT: Color = Color::rgb(0xCF, 0xC8, 0xE0);
pub const MUT: Color = Color::rgb(0x9A, 0x93, 0xAE);
pub const FAINT: Color = Color::rgb(0x6C, 0x66, 0x82);
/// Brand accent (amethyst).
pub const VIO: Color = Color::rgb(0xB5, 0x9B, 0xFF);
pub const VIO_HI: Color = Color::rgb(0xCD, 0xBC, 0xFF);
pub const VIO_LO: Color = Color::rgb(0x8E, 0x6C, 0xF0);
/// Ink drawn on top of the accent colour.
pub const VIO_DARK: Color = Color::rgb(0x14, 0x0B, 0x2C);
/// Selected navigation / tinted accent surface.
pub const ACT: Color = Color::rgb(0x2A, 0x21, 0x45);
pub const ACT_TXT: Color = Color::rgb(0xDC, 0xD0, 0xFF);
pub const GREEN: Color = Color::rgb(0x52, 0xDD, 0xA6);
pub const GREEN_DARK: Color = Color::rgb(0x0C, 0x2A, 0x20);
pub const AMBER: Color = Color::rgb(0xF5, 0xBA, 0x5C);
pub const AMBER_DARK: Color = Color::rgb(0x2B, 0x1D, 0x05);
pub const RED: Color = Color::rgb(0xF2, 0x6B, 0x7E);
pub const RED_DARK: Color = Color::rgb(0x31, 0x10, 0x18);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Store,
    Library,
    Product,
    StoreProduct,
    Settings,
    /// Own account profile, reached from the account badge menu.
    Profile,
    /// Full-window account screen (sign-in, sign-up, management).
    Account,
    /// Another account's profile, opened from a friend row or a typed handle.
    ProfileOther,
    /// Editor for the own public profile, opened from "Modifier le profil".
    ProfileEdit,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FamilyPolicyField {
    ProfileDiscovery,
    FriendRequests,
    Chat,
    ExternalConnections,
    MatureContent,
    PurchaseApproval,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Go(Page),
    /// Opens or closes the dropdown under the account badge (top right).
    ToggleAccountMenu,
    ToggleFriendsPanel,
    /// Shows or hides the add-a-friend field inside the friends drawer.
    ToggleFriendsAdd,
    /// Swallows pointer input so nothing under an overlay reacts.
    BlockPointer,
    CloseAccountMenu,
    /// Account menu shortcut to Settings, category "Compte et sécurité".
    OpenAccountSettings,
    /// Startup sign-in prompt.
    LoginPromptSignIn,
    LoginPromptRegister,
    LoginPromptLater,
    LoginPromptToggleSnooze,
    LoginPromptCycleSnooze,
    CheckForUpdates,
    OpenUpdateNotes,
    DownloadUpdate,
    InstallUpdate,
    LibFilter(usize),
    LibStatusFilter(usize),
    SetLibrarySort(usize),
    SetStartupPage(usize),
    SelectSettingsCategory(usize),
    ToggleCloseAfterLaunch,
    ToggleKeepAgentRunningOnClose,
    ToggleConfirmBeforeRemove,
    ToggleNotifications,
    SetAccentColor(u32),
    FocusAccentHex,
    AccentSvPicker,
    AccentHuePicker,
    AdjustAccentComponent(u8, i16),
    SaveAccentColor,
    ToggleLanguageMenu,
    SetLanguage(usize),
    ToggleCurrencyMenu,
    SetCurrency(usize),
    RefreshLibrary,
    ScanGames,
    CancelScan,
    ImportDetectedGame(usize),
    ImportAllDetectedGames,
    FocusLibrarySearch,
    ClearSearch,
    ClearLibraryFilters,
    ShowMoreGames,
    EditExecutable,
    ChangeGameCover,
    ResetGameCover,
    SaveExecutable,
    CancelExecutableEdit,
    LaunchGame(usize),
    OpenGameFolder(usize),
    SelectInstallLocation(usize),
    SetPrimaryInstallLocation(usize),
    RemoveSecondaryInstallLocation(usize),
    RemoveGame(usize),
    ConfirmRemoveGame,
    CancelRemoveGame,
    ConfirmRemoveSecondaryLocation,
    CancelRemoveSecondaryLocation,
    SelectGame(usize),
    FocusStoreSearch,
    ClearStoreSearch,
    SetStoreGenre(usize),
    ToggleStoreSort,
    ClearStoreFilters,
    SearchStore,
    ShowMoreStore,
    SyncMasterCatalog,
    SelectCatalogGame(u64),
    BackToStore,
    OpenCatalogStore(usize),
    OpenCatalogDetailPromotion(usize),
    FocusAccountEmail,
    FocusAccountPassword,
    FocusAccountPasswordConfirm,
    FocusRegisterDisplayName,
    FocusRegisterFirstName,
    FocusRegisterLastName,
    CycleRegisterAgeBand,
    FocusRegisterHandle,
    FocusAccountProof,
    FocusAccountCode,
    FocusSocialHandle,
    FocusSocialBio,
    FocusFriendHandle,
    AccountSaveSocialProfile,
    AccountUploadAvatar,
    AccountUploadBanner,
    AccountDeleteAvatar,
    AccountDeleteBanner,
    AccountRequestFriend,
    AccountAcceptFriendRequest(usize),
    AccountDeclineFriendRequest(usize),
    AccountCancelFriendRequest(usize),
    AccountRemoveFriend(usize),
    AccountBlockFriend(usize),
    AccountExportData,
    AccountCreateFamily,
    AccountInviteFamilyChild,
    AccountAcceptFamilyInvitation(usize),
    AccountDeclineFamilyInvitation(usize),
    AccountRemoveFamilyChild(usize),
    ToggleFamilyChildPolicy(usize, FamilyPolicyField),
    SetFamilyChildAgeCategory(usize, i16),
    SetSocialProfileVisibility(usize),
    SetSocialActivityVisibility(usize),
    ToggleSocialPresence,
    ToggleSocialGameActivity,
    AccountChangePassword,
    AccountSwitchLogin,
    AccountSwitchRegistration,
    AccountRegisterNext,
    AccountRegisterBack,
    AccountCheckHandle,
    AccountUseHandleSuggestion(usize),
    AccountToggleRemember,
    AccountTogglePasswordVisibility,
    AccountSubmitLogin,
    AccountSubmitRegistration,
    AccountVerifyEmail,
    AccountResendVerification,
    AccountBeginTotp,
    AccountBeginPasskey,
    AccountRecoverTotp,
    AccountProceedTotpConfirm,
    AccountCopyTotpUri,
    AccountConfirmTotp,
    AccountSelectFactor(usize),
    AccountSubmitTotpLogin,
    AccountReauthenticate,
    AccountRevokeSession(usize),
    AccountRevokePasskey(usize),
    AccountAddPasskey,
    AccountUsePasskey,
    AccountRevokeOthers,
    /// Sends a password-reset link to the signed-in account's e-mail address.
    AccountSendOwnResetLink,
    AccountLogout,
    AccountUseRecoveryCode,
    AccountSubmitRecoveryLogin,
    AccountBackToTotp,
    AccountForgotPassword,
    AccountSendReset,
    AccountConfirmReset,
    AccountCopyRecoveryCodes,
    AccountFinishRecoveryCodes,
    CloseAccountWindow,
    OpenFriendProfile(usize),
    ViewTypedProfile,
    ProfileRequestFriend,
    ProfileRemoveFriend,
}

/// How a hit region reacts when the pointer (or keyboard focus) is on it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hover {
    /// Accent outline and faint tint: buttons, pills, navigation.
    Glow,
    /// Stronger accent outline with a light wash: game cards.
    Card,
    /// Light wash only: rows and ghost buttons.
    Soft,
    /// Red tint: destructive actions.
    Danger,
    /// No visible reaction (invisible blockers).
    None,
}

/// A clickable region recorded while a page is drawn (page coordinates).
#[derive(Clone, Copy)]
pub struct Hit {
    pub rect: Rect,
    pub radius: u32,
    pub action: Action,
    /// Fixed to the window (sidebar) instead of scrolling with the page.
    pub fixed: bool,
    pub hover: Hover,
}

/// UI state that changes what the pages show.
#[derive(Clone, Copy, Default)]
pub struct State {
    pub lib_filter: usize,
}

// ------------------------------------------------------- fast rounded shapes
// GhostEngine's anti-aliased rounded-rectangle primitives evaluate coverage for
// every pixel of the rectangle (about 20 ms for a 1100x230 panel). Interiors
// are plain rectangles; only the four r x r corner quads need coverage maths.

/// Blends `c` over a rectangle, clipped to the framebuffer (any sign of x / y).
pub fn fb_fill(fb: &mut Framebuffer, x: i32, y: i32, w: i32, h: i32, c: Color) {
    let (fw, fh) = (fb.width() as i32, fb.height() as i32);
    let (x0, y0, x1, y1) = (x.max(0), y.max(0), (x + w).min(fw), (y + h).min(fh));
    if x1 <= x0 || y1 <= y0 || c.a == 0 {
        return;
    }
    let r = Rect::new(x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32);
    if c.a == 255 {
        fill_rect(fb, r, c);
    } else {
        ghostengine::blend_rect_clipped(fb, r, r, c);
    }
}

fn fb_blend_px(fb: &mut Framebuffer, x: i32, y: i32, c: Color, coverage: f32) {
    if x < 0 || y < 0 || coverage <= 0.0 {
        return;
    }
    let a = (f32::from(c.a) * coverage.min(1.0)).round() as u8;
    if a == 0 {
        return;
    }
    if let Some(cur) = fb.get_pixel(x as u32, y as u32) {
        fb.set_pixel(
            x as u32,
            y as u32,
            Color::rgba(c.r, c.g, c.b, a).blend_over(cur),
        );
    }
}

/// Visits each pixel of the four corner quads with the distance of its centre
/// from the corner circle's centre.
fn for_corner_pixels(x: i32, y: i32, w: i32, h: i32, r: i32, mut visit: impl FnMut(i32, i32, f32)) {
    let rf = r as f32;
    for (ox, oy, cx, cy) in [
        (x, y, x + r, y + r),
        (x + w - r, y, x + w - r, y + r),
        (x, y + h - r, x + r, y + h - r),
        (x + w - r, y + h - r, x + w - r, y + h - r),
    ] {
        for j in 0..r {
            for i in 0..r {
                let (px, py) = (ox + i, oy + j);
                let (dx, dy) = (cx as f32 - (px as f32 + 0.5), cy as f32 - (py as f32 + 0.5));
                visit(px, py, (dx * dx + dy * dy).sqrt());
            }
        }
        let _ = rf;
    }
}

/// Anti-aliased filled rounded rectangle.
pub fn fb_fill_rrect(fb: &mut Framebuffer, x: i32, y: i32, w: i32, h: i32, r: i32, c: Color) {
    if w <= 0 || h <= 0 || c.a == 0 {
        return;
    }
    let r = r.max(0).min(w / 2).min(h / 2);
    if r == 0 {
        fb_fill(fb, x, y, w, h, c);
        return;
    }
    fb_fill(fb, x + r, y, w - 2 * r, h, c);
    fb_fill(fb, x, y + r, r, h - 2 * r, c);
    fb_fill(fb, x + w - r, y + r, r, h - 2 * r, c);
    let rf = r as f32;
    for_corner_pixels(x, y, w, h, r, |px, py, d| {
        fb_blend_px(fb, px, py, c, (rf - d + 0.5).clamp(0.0, 1.0));
    });
}

/// Anti-aliased one-pixel outline of a rounded rectangle.
pub fn fb_stroke_rrect(fb: &mut Framebuffer, x: i32, y: i32, w: i32, h: i32, r: i32, c: Color) {
    if w <= 1 || h <= 1 || c.a == 0 {
        return;
    }
    let r = r.max(0).min(w / 2).min(h / 2);
    fb_fill(fb, x + r, y, w - 2 * r, 1, c);
    fb_fill(fb, x + r, y + h - 1, w - 2 * r, 1, c);
    if r == 0 {
        fb_fill(fb, x, y + 1, 1, h - 2, c);
        fb_fill(fb, x + w - 1, y + 1, 1, h - 2, c);
        return;
    }
    fb_fill(fb, x, y + r, 1, h - 2 * r, c);
    fb_fill(fb, x + w - 1, y + r, 1, h - 2 * r, c);
    let rf = r as f32;
    for_corner_pixels(x, y, w, h, r, |px, py, d| {
        let outer = (rf - d + 0.5).clamp(0.0, 1.0);
        let inner = (d - (rf - 1.0) + 0.5).clamp(0.0, 1.0);
        fb_blend_px(fb, px, py, c, outer * inner);
    });
}

pub fn hex(s: &str) -> Color {
    let s = s.trim_start_matches('#');
    let v = u32::from_str_radix(s, 16).expect("hex color");
    Color::rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// Same colour with a different alpha.
pub fn alpha(c: Color, a: u8) -> Color {
    Color::rgba(c.r, c.g, c.b, a)
}

#[derive(Clone, Copy)]
pub enum W {
    Reg,
    Med,
    Semi,
    Bold,
    Disp,
}

pub struct Fonts {
    pub reg: FontFace,
    pub med: FontFace,
    pub semi: FontFace,
    pub bold: FontFace,
    pub disp: FontFace,
}

impl Fonts {
    pub fn load(dir: &std::path::Path) -> Result<Self, String> {
        let load = |name: &str| -> Result<FontFace, String> {
            // Keep the native PathBuf representation end-to-end. Converting a
            // Windows verbatim path to a String and parsing it again can retain
            // `/` separators, which Win32 rejects after the \\?\ prefix.
            let path = dir.join(name);
            let display_path = path.display();
            let bytes = std::fs::read(&path).map_err(|e| format!("{display_path}: {e}"))?;
            FontFace::from_bytes(&bytes).map_err(|e| format!("{display_path}: {e}"))
        };
        Ok(Self {
            reg: load("Inter-Regular.otf")?,
            med: load("Inter-Medium.otf")?,
            semi: load("Inter-SemiBold.otf")?,
            bold: load("Inter-Bold.otf")?,
            disp: load("InterDisplay-Bold.otf")?,
        })
    }
    fn get(&self, w: W) -> &FontFace {
        match w {
            W::Reg => &self.reg,
            W::Med => &self.med,
            W::Semi => &self.semi,
            W::Bold => &self.bold,
            W::Disp => &self.disp,
        }
    }
}

pub fn rect(x: i32, y: i32, w: i32, h: i32) -> Rect {
    Rect::new(
        x.max(0) as u32,
        y.max(0) as u32,
        w.max(0) as u32,
        h.max(0) as u32,
    )
}

// ------------------------------------------------------------------- icons
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Icon {
    Library,
    Gem,
    Gear,
    Search,
    Refresh,
    Play,
    Back,
    Folder,
    Check,
    Alert,
    Close,
    Trash,
    Image,
    Edit,
    Info,
    Sliders,
    Contrast,
    Bag,
    Bell,
    AddFriend,
}

// -------------------------------------------------------------- placeholders
/// Deterministic, original placeholder colours derived from a game name.
/// No artwork is reproduced: the same name always gives the same gradient.
pub fn placeholder_colors(name: &str) -> (Color, Color) {
    let mut hash: u32 = 0x811C_9DC5;
    for byte in name.trim().to_lowercase().bytes() {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    let hue = (hash % 360) as f32;
    (hsl(hue, 0.50, 0.30), hsl((hue + 38.0) % 360.0, 0.55, 0.09))
}

fn hsl(h: f32, s: f32, l: f32) -> Color {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;
    let (r, g, b) = match h as u32 / 60 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let to_u8 = |v: f32| ((v + m).clamp(0.0, 1.0) * 255.0).round() as u8;
    Color::rgb(to_u8(r), to_u8(g), to_u8(b))
}

pub struct Painter<'a> {
    pub fb: Framebuffer,
    pub hits: Vec<Hit>,
    fonts: &'a Fonts,
    covers: Option<&'a CoverStore>,
    scratch: Framebuffer,
    scale: f32,
    accent: u32,
    locale: usize,
}

impl<'a> Painter<'a> {
    /// Reuses an existing page framebuffer for a small overlay update.
    pub fn from_framebuffer(fb: Framebuffer, fonts: &'a Fonts) -> Self {
        Self {
            fb,
            hits: Vec::new(),
            fonts,
            covers: None,
            scratch: Framebuffer::new(1, 1, BG).expect("scratch"),
            scale: 1.0,
            accent: 0xB59BFF,
            locale: crate::locale::DEFAULT_LOCALE,
        }
    }

    /// A tiny throw-away painter sharing fonts and scale, used to measure layouts.
    pub fn scratch(&self) -> Painter<'a> {
        Painter::new(8, 8, self.fonts).with_scale(self.scale)
    }

    pub fn new(width: u32, height: u32, fonts: &'a Fonts) -> Self {
        Self {
            fb: Framebuffer::new(width.max(1), height.max(1), BG).expect("framebuffer"),
            hits: Vec::new(),
            fonts,
            covers: None,
            scratch: Framebuffer::new(1, 1, BG).expect("scratch"),
            scale: 1.0,
            accent: 0xB59BFF,
            locale: crate::locale::DEFAULT_LOCALE,
        }
    }

    /// Scales logical UI coordinates and typography into physical pixels.
    pub fn with_accent(mut self, accent: u32) -> Self {
        self.accent = accent & 0x00FF_FFFF;
        self
    }

    /// Sets the language used for launcher-owned interface copy.
    /// Index of the active UI locale (see `locale.rs`).
    #[must_use]
    pub fn locale(&self) -> usize {
        self.locale
    }

    pub fn with_locale(mut self, locale: usize) -> Self {
        self.locale = locale;
        self
    }

    /// Selected accent colour in RGB form.
    pub fn accent_color(&self) -> Color {
        let value = self.accent;
        Color::rgb((value >> 16) as u8, (value >> 8) as u8, value as u8)
    }

    /// Accent colour with the requested opacity, used by page and sidebar gradients.
    pub fn accent_tint(&self, alpha: u8) -> Color {
        let color = self.accent_color();
        Color::rgba(color.r, color.g, color.b, alpha)
    }

    fn themed_color(&self, color: Color) -> Color {
        let rgb = (color.r, color.g, color.b);
        let accent = self.accent_color();
        let mix = |target: Color, amount: f32| {
            Color::rgb(
                (accent.r as f32 + (target.r as f32 - accent.r as f32) * amount).round() as u8,
                (accent.g as f32 + (target.g as f32 - accent.g as f32) * amount).round() as u8,
                (accent.b as f32 + (target.b as f32 - accent.b as f32) * amount).round() as u8,
            )
        };
        let luminance =
            (0.2126 * accent.r as f32 + 0.7152 * accent.g as f32 + 0.0722 * accent.b as f32)
                / 255.0;
        let contrast = if luminance > 0.58 {
            Color::rgb(0x18, 0x12, 0x24)
        } else {
            Color::rgb(0xF8, 0xF5, 0xFF)
        };
        let target = if rgb == (VIO.r, VIO.g, VIO.b) {
            Some(accent)
        } else if rgb == (VIO_HI.r, VIO_HI.g, VIO_HI.b) {
            Some(mix(Color::WHITE, 0.24))
        } else if rgb == (VIO_LO.r, VIO_LO.g, VIO_LO.b) {
            Some(mix(Color::rgb(0x00, 0x00, 0x00), 0.22))
        } else if rgb == (ACT.r, ACT.g, ACT.b) {
            Some(mix(Color::rgb(0x0B, 0x0A, 0x11), 0.78))
        } else if rgb == (ACT_TXT.r, ACT_TXT.g, ACT_TXT.b) {
            Some(Color::rgb(0xF8, 0xF5, 0xFF))
        } else if rgb == (VIO_DARK.r, VIO_DARK.g, VIO_DARK.b) {
            Some(contrast)
        } else {
            None
        };
        target.map_or(color, |mapped| {
            Color::rgba(mapped.r, mapped.g, mapped.b, color.a)
        })
    }

    pub fn with_scale(mut self, scale: f32) -> Self {
        self.scale = if scale.is_finite() {
            scale.clamp(0.75, 2.0)
        } else {
            1.0
        };
        self
    }

    fn px(&self, value: i32) -> i32 {
        (value as f32 * self.scale).round() as i32
    }
    fn pf(&self, value: f32) -> f32 {
        value * self.scale
    }

    /// Converts a logical rectangle using its absolute edges. This keeps
    /// adjacent drawing and hit-test rectangles identical at fractional scales.
    fn scaled_rect(scale: f32, x: i32, y: i32, w: i32, h: i32) -> (i32, i32, i32, i32) {
        let px = |value: i32| (value as f32 * scale).round() as i32;
        let (x0, y0) = (px(x), px(y));
        let (x1, y1) = (px(x + w), px(y + h));
        (x0, y0, x1 - x0, y1 - y0)
    }

    fn px_rect(&self, x: i32, y: i32, w: i32, h: i32) -> (i32, i32, i32, i32) {
        Self::scaled_rect(self.scale, x, y, w, h)
    }

    /// Fills the final physical rows up to an absolute logical bottom edge.
    /// Using the absolute edge avoids one-pixel seams caused by independently
    /// rounding a position and a height at non-integer UI scales.
    pub fn fill_to_bottom_edge(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        bottom_y: i32,
        rows: i32,
        color: Color,
    ) {
        let x0 = self.px(x);
        let x1 = self.px(x + w);
        let y1 = self.px(bottom_y);
        let y0 = (y1 - self.px(rows.max(1))).max(self.px(y));
        let color = self.themed_color(color);
        fb_fill(&mut self.fb, x0, y0, x1 - x0, y1 - y0, color);
    }

    pub fn with_covers(mut self, covers: &'a CoverStore) -> Self {
        self.covers = Some(covers);
        self
    }

    pub fn width_px(&self) -> i32 {
        self.fb.width() as i32
    }

    // ---- artwork -------------------------------------------------------
    /// Draws a decoded cover image into the rectangle (mipmapped when the aspect
    /// matches, otherwise centre-cropped with bilinear sampling). False if no image.
    #[allow(clippy::too_many_arguments)] // Explicit drawing geometry is intentional in this low-level painter API.
    pub fn draw_cover_for_game(
        &mut self,
        catalogue_game_id: &str,
        installation_id: &str,
        title: &str,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
    ) -> bool {
        let Some(store) = self.covers else {
            return false;
        };
        let Some(mips) = store
            .get_for_game(catalogue_game_id, installation_id, title)
            .or_else(|| store.get(title))
        else {
            return false;
        };
        let base = &mips.levels()[0];
        let (bw, bh) = (base.width() as i64, base.height() as i64);
        // Derive the extent from the same absolute edges used by adjacent
        // overlays. Rounding x/y and w/h independently can leave a one-pixel
        // seam at non-integer UI scales (most visible on bright cover art).
        let (px_x, px_y) = (self.px(x), self.px(y));
        let dest = rect(px_x, px_y, self.px(x + w) - px_x, self.px(y + h) - px_y);
        if ((w as i64 * bh) - (h as i64 * bw)).abs() * 20 <= w as i64 * bh {
            draw_mipmapped_texture_clipped(&mut self.fb, mips, dest, dest);
        } else {
            let (sw, sh) = if (bw * h as i64) > (bh * w as i64) {
                (bh * w as i64 / h as i64, bh)
            } else {
                (bw, bw * h as i64 / w as i64)
            };
            let src = Rect::new(
                ((bw - sw) / 2) as u32,
                ((bh - sh) / 2) as u32,
                sw as u32,
                sh as u32,
            );
            draw_texture_region_clipped(
                &mut self.fb,
                base,
                src,
                dest,
                TextureFilter::Bilinear,
                dest,
            );
        }
        true
    }

    /// Draws a decoded texture into a destination rectangle using centred
    /// aspect-fill cropping. The destination is clipped to the framebuffer.
    pub fn draw_profile_texture(
        &mut self,
        texture: &ghostengine::Texture,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
    ) {
        if w <= 0 || h <= 0 || texture.width() == 0 || texture.height() == 0 {
            return;
        }
        let bw = texture.width() as i64;
        let bh = texture.height() as i64;
        let (sw, sh) = if bw * h as i64 > bh * w as i64 {
            (bh * w as i64 / h as i64, bh)
        } else {
            (bw, bw * h as i64 / w as i64)
        };
        let src = Rect::new(
            ((bw - sw) / 2) as u32,
            ((bh - sh) / 2) as u32,
            sw.max(1) as u32,
            sh.max(1) as u32,
        );
        let (px_x, px_y) = (self.px(x), self.px(y));
        let dest = rect(px_x, px_y, self.px(x + w) - px_x, self.px(y + h) - px_y);
        draw_texture_region_clipped(
            &mut self.fb,
            texture,
            src,
            dest,
            TextureFilter::Bilinear,
            dest,
        );
    }

    /// Draws a decoded texture (aspect-fill, centred crop) through an
    /// anti-aliased rounded-rectangle mask. With `radius >= min(w, h) / 2` the
    /// mask is a true circle, which is how avatars are drawn.
    ///
    /// The mask is applied while the texture is sampled, so nothing outside the
    /// shape is ever written: the surface behind it (flat, gradient or banner)
    /// is left untouched instead of being repainted around a square image.
    pub fn draw_profile_texture_rounded(
        &mut self,
        texture: &ghostengine::Texture,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        radius: i32,
    ) {
        let (tw, th) = (texture.width() as i64, texture.height() as i64);
        if w <= 0 || h <= 0 || tw == 0 || th == 0 {
            return;
        }
        let (dx0, dy0) = (self.px(x), self.px(y));
        let (dw, dh) = (self.px(x + w) - dx0, self.px(y + h) - dy0);
        if dw <= 0 || dh <= 0 {
            return;
        }
        // Centred aspect-fill crop of the source, in texel units.
        let (sw, sh) = if tw * dh as i64 > th * dw as i64 {
            (th as f32 * dw as f32 / dh as f32, th as f32)
        } else {
            (tw as f32, tw as f32 * dh as f32 / dw as f32)
        };
        let (sx0, sy0) = ((tw as f32 - sw) / 2.0, (th as f32 - sh) / 2.0);
        let (half_w, half_h) = (dw as f32 / 2.0, dh as f32 / 2.0);
        let corner = (self.px(radius) as f32).clamp(0.0, half_w.min(half_h));
        let (cx, cy) = (dx0 as f32 + half_w, dy0 as f32 + half_h);
        // Several taps per output pixel keep large source images from aliasing.
        let taps = ((sw / dw as f32).max(sh / dh as f32).ceil() as i32).clamp(1, 4);
        let pixels = texture.pixels();
        let sample = |u: f32, v: f32| -> [f32; 4] {
            let u = (u - 0.5).clamp(0.0, (tw - 1) as f32);
            let v = (v - 0.5).clamp(0.0, (th - 1) as f32);
            let (x0, y0) = (u.floor() as i64, v.floor() as i64);
            let (x1, y1) = ((x0 + 1).min(tw - 1), (y0 + 1).min(th - 1));
            let (fx, fy) = (u - x0 as f32, v - y0 as f32);
            let mut acc = [0.0_f32; 4];
            for (px, py, weight) in [
                (x0, y0, (1.0 - fx) * (1.0 - fy)),
                (x1, y0, fx * (1.0 - fy)),
                (x0, y1, (1.0 - fx) * fy),
                (x1, y1, fx * fy),
            ] {
                let c = pixels[(py * tw + px) as usize];
                let a = f32::from(c.a) / 255.0 * weight;
                // Premultiplied accumulation avoids dark fringes on transparency.
                acc[0] += f32::from(c.r) * a;
                acc[1] += f32::from(c.g) * a;
                acc[2] += f32::from(c.b) * a;
                acc[3] += a;
            }
            acc
        };
        let (fw, fh) = (self.fb.width() as i32, self.fb.height() as i32);
        for py in dy0.max(0)..(dy0 + dh).min(fh) {
            for px in dx0.max(0)..(dx0 + dw).min(fw) {
                // Signed distance to the rounded rectangle, one pixel wide ramp.
                let qx = (px as f32 + 0.5 - cx).abs() - (half_w - corner);
                let qy = (py as f32 + 0.5 - cy).abs() - (half_h - corner);
                let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
                let distance = outside + qx.max(qy).min(0.0) - corner;
                let coverage = (0.5 - distance).clamp(0.0, 1.0);
                if coverage <= 0.0 {
                    continue;
                }
                let mut acc = [0.0_f32; 4];
                for ty in 0..taps {
                    for tx in 0..taps {
                        let u = sx0
                            + ((px - dx0) as f32 + (tx as f32 + 0.5) / taps as f32) * sw
                                / dw as f32;
                        let v = sy0
                            + ((py - dy0) as f32 + (ty as f32 + 0.5) / taps as f32) * sh
                                / dh as f32;
                        let s = sample(u, v);
                        for (total, part) in acc.iter_mut().zip(s) {
                            *total += part;
                        }
                    }
                }
                let n = (taps * taps) as f32;
                let alpha_sum = acc[3] / n;
                if alpha_sum <= 0.0 {
                    continue;
                }
                let channel = |i: usize| (acc[i] / n / alpha_sum).round().clamp(0.0, 255.0) as u8;
                let source = Color::rgba(
                    channel(0),
                    channel(1),
                    channel(2),
                    (alpha_sum * coverage * 255.0).round().clamp(0.0, 255.0) as u8,
                );
                if let Some(current) = self.fb.get_pixel(px as u32, py as u32) {
                    self.fb
                        .set_pixel(px as u32, py as u32, source.blend_over(current));
                }
            }
        }
    }

    /// Draws a decoded texture as a circle of diameter `size`.
    pub fn draw_profile_texture_circle(
        &mut self,
        texture: &ghostengine::Texture,
        x: i32,
        y: i32,
        size: i32,
    ) {
        self.draw_profile_texture_rounded(texture, x, y, size, size, size / 2 + 1);
    }

    /// Original generated artwork used when a game has no cover of its own.
    pub fn placeholder_cover(&mut self, title: &str, x: i32, y: i32, w: i32, h: i32) {
        let (top, bottom) = placeholder_colors(title);
        self.gradient(x, y, w, h, 160.0, &[(0.0, top), (1.0, bottom)]);
        self.glow(
            x + w / 4,
            y + h / 5,
            (w.max(h) as f32 * 0.85) as i32,
            Color::rgba(255, 255, 255, 46),
            x,
            y,
            w,
            h,
        );
        let initial = title
            .chars()
            .find(|c| c.is_alphanumeric())
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_default();
        if !initial.is_empty() {
            let size = (h as f32 * 0.42).max(24.0);
            let tw = self.width(&initial, size, W::Disp).round() as i32;
            self.text(
                x + (w - tw) / 2,
                y + (h - (size * 1.2) as i32) / 2 - h / 14,
                (size * 1.2) as i32,
                &initial,
                size,
                W::Disp,
                Color::rgba(255, 255, 255, 44),
            );
        }
    }

    /// Real cover when available, original placeholder otherwise. True if a real cover was drawn.
    #[allow(clippy::too_many_arguments)] // Explicit drawing geometry is intentional in this low-level painter API.
    pub fn cover_or_placeholder(
        &mut self,
        catalogue_game_id: &str,
        installation_id: &str,
        title: &str,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
    ) -> bool {
        if self.draw_cover_for_game(catalogue_game_id, installation_id, title, x, y, w, h) {
            true
        } else {
            self.placeholder_cover(title, x, y, w, h);
            false
        }
    }

    /// Smooth dark band over the lower part of artwork so white titles stay readable.
    pub fn scrim(&mut self, x: i32, y: i32, w: i32, h: i32, from: f32, strength: u8) {
        let band = (h as f32 * from) as i32;
        self.gradient(
            x,
            y + h - band,
            w,
            band,
            180.0,
            &[
                (0.0, Color::rgba(8, 6, 14, 0)),
                (1.0, Color::rgba(8, 6, 14, strength)),
            ],
        );
    }

    /// Blurs a copy of the artwork into a banner background.
    #[allow(clippy::too_many_arguments)] // Explicit drawing geometry is intentional in this low-level painter API.
    pub fn blurred_cover_banner(
        &mut self,
        catalogue_game_id: &str,
        installation_id: &str,
        title: &str,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
    ) {
        let mut tile = Painter::new(
            self.px(w).max(1) as u32,
            self.px(h).max(1) as u32,
            self.fonts,
        )
        .with_scale(self.scale);
        tile.covers = self.covers;
        if !tile.draw_cover_for_game(catalogue_game_id, installation_id, title, 0, 0, w, h) {
            tile.placeholder_cover(title, 0, 0, w, h);
        }
        let mut scratch = EffectScratch::default();
        apply_gaussian_blur(&mut tile.fb, 28, &mut scratch);
        self.blit(&tile.fb, x, y);
    }

    /// Copies an opaque framebuffer into the page at (x, y).
    pub fn blit(&mut self, src: &Framebuffer, x: i32, y: i32) {
        let (sw, sh) = (src.width() as i32, src.height() as i32);
        let (x, y) = (self.px(x), self.px(y));
        let (fw, fh) = (self.fb.width() as i32, self.fb.height() as i32);
        for row in 0..sh {
            let dy = y + row;
            if dy < 0 || dy >= fh {
                continue;
            }
            let (x0, x1) = (x.max(0), (x + sw).min(fw));
            if x1 <= x0 {
                continue;
            }
            let s0 = (row * sw + (x0 - x)) as usize;
            let len = (x1 - x0) as usize;
            let d0 = (dy * fw + x0) as usize;
            self.fb.pixels_mut()[d0..d0 + len].copy_from_slice(&src.pixels()[s0..s0 + len]);
        }
    }

    #[allow(clippy::too_many_arguments)] // Explicit drawing geometry is intentional in this low-level painter API.
    pub fn hit(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        radius: i32,
        action: Action,
        fixed: bool,
    ) {
        self.hit_with(x, y, w, h, radius, action, fixed, Hover::Glow);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn hit_with(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        radius: i32,
        action: Action,
        fixed: bool,
        hover: Hover,
    ) {
        let (x, y, w, h) = self.px_rect(x, y, w, h);
        let scaled_rect = rect(x, y, w, h);
        let scaled_radius = self.px(radius).max(0) as u32;
        self.hits.push(Hit {
            rect: scaled_rect,
            radius: scaled_radius,
            action,
            fixed,
            hover,
        });
    }

    // ---- shapes -------------------------------------------------------
    pub fn fill(&mut self, x: i32, y: i32, w: i32, h: i32, c: Color) {
        let (x, y, w, h) = self.px_rect(x, y, w, h);
        let c = self.themed_color(c);
        fb_fill(&mut self.fb, x, y, w, h, c);
    }

    pub fn rrect(&mut self, x: i32, y: i32, w: i32, h: i32, r: i32, c: Color) {
        let (x, y, w, h) = self.px_rect(x, y, w, h);
        let r = self.px(r);
        let c = self.themed_color(c);
        fb_fill_rrect(&mut self.fb, x, y, w, h, r, c);
    }

    pub fn rrect_line(&mut self, x: i32, y: i32, w: i32, h: i32, r: i32, c: Color) {
        let (x, y, w, h) = self.px_rect(x, y, w, h);
        let r = self.px(r);
        let c = self.themed_color(c);
        fb_stroke_rrect(&mut self.fb, x, y, w, h, r, c);
    }

    pub fn circle(&mut self, cx: i32, cy: i32, r: i32, c: Color) {
        let (cx, cy, r) = (self.px(cx), self.px(cy), self.px(r).max(0) as u32);
        let c = self.themed_color(c);
        fill_circle_aa(&mut self.fb, Point::new(cx, cy), r, c);
    }

    pub fn poly(&mut self, pts: &[(f32, f32)], c: Color) {
        let v: Vec<Point> = pts
            .iter()
            .map(|&(x, y)| Point::new(self.pf(x).round() as i32, self.pf(y).round() as i32))
            .collect();
        let c = self.themed_color(c);
        fill_polygon_aa(&mut self.fb, &v, c);
    }

    /// Soft drop shadow under a rounded rectangle (drawn before the shape itself).
    #[allow(clippy::too_many_arguments)] // Explicit drawing geometry is intentional in this low-level painter API.
    pub fn shadow(&mut self, x: i32, y: i32, w: i32, h: i32, r: i32, spread: i32, strength: u8) {
        for i in 0..spread {
            let t = 1.0 - i as f32 / spread as f32;
            let a = (f32::from(strength) * t * t / (spread as f32 * 0.55))
                .round()
                .clamp(0.0, 255.0) as u8;
            if a == 0 {
                continue;
            }
            self.rrect(
                x - i,
                y - i + spread / 2,
                w + 2 * i,
                h + 2 * i,
                r + i,
                Color::rgba(0, 0, 0, a),
            );
        }
    }

    /// CSS-like linear gradient (`angle` in degrees, 180 = top to bottom).
    pub fn gradient(&mut self, x: i32, y: i32, w: i32, h: i32, angle: f32, stops: &[(f32, Color)]) {
        if w <= 0 || h <= 0 {
            return;
        }
        // Convert both absolute edges from logical coordinates. Keep the
        // logical origin intact until the far edge has been converted.
        let (right, bottom) = (self.px(x + w), self.px(y + h));
        let (x, y) = (self.px(x), self.px(y));
        let (w, h) = (right - x, bottom - y);
        let a = angle.to_radians();
        let (dx, dy) = (a.sin(), -a.cos());
        let len = (w as f32 * dx).abs() + (h as f32 * dy).abs();
        let (cx, cy) = (x as f32 + w as f32 / 2.0, y as f32 + h as f32 / 2.0);
        let start = Vector {
            x: cx - dx * len / 2.0,
            y: cy - dy * len / 2.0,
        };
        let end = Vector {
            x: cx + dx * len / 2.0,
            y: cy + dy * len / 2.0,
        };
        let stops = stops
            .iter()
            .map(|&(position, color)| GradientStop {
                position,
                color: self.themed_color(color),
            })
            .collect();
        let g = Gradient::new(stops).expect("gradient");
        fill_rect_linear_gradient_parallel(&mut self.fb, rect(x, y, w, h), start, end, &g);
    }

    /// Radial light: `color` at the centre fading to transparent, clipped to a rectangle.
    #[allow(clippy::too_many_arguments)]
    pub fn glow(
        &mut self,
        cx: i32,
        cy: i32,
        radius: i32,
        color: Color,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
    ) {
        if w <= 0 || h <= 0 || radius <= 0 {
            return;
        }
        let (cx, cy, radius, x, y, w, h) = (
            self.px(cx),
            self.px(cy),
            self.px(radius),
            self.px(x),
            self.px(y),
            self.px(w),
            self.px(h),
        );
        let color = self.themed_color(color);
        let g = Gradient::new(vec![
            GradientStop {
                position: 0.0,
                color,
            },
            GradientStop {
                position: 1.0,
                color: alpha(color, 0),
            },
        ])
        .expect("gradient");
        fill_rect_radial_gradient_parallel(
            &mut self.fb,
            rect(x, y, w, h),
            Vector {
                x: cx as f32,
                y: cy as f32,
            },
            radius as f32,
            &g,
        );
    }

    /// Gradient inside a rounded rectangle; `bg` is the colour behind it.
    #[allow(clippy::too_many_arguments)]
    pub fn gradient_rrect(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        r: i32,
        angle: f32,
        stops: &[(f32, Color)],
        bg: Color,
    ) {
        self.gradient(x, y, w, h, angle, stops);
        self.round_corners(x, y, w, h, r, bg);
    }

    /// Clips an already painted rectangle to rounded corners. The corner
    /// pixels are restored from the pixels immediately outside the rectangle,
    /// so artwork reveals the actual surface beneath it (including blurred
    /// banners) instead of painting a hard-coded, often incorrect background.
    pub fn round_corners(&mut self, x: i32, y: i32, w: i32, h: i32, r: i32, fallback: Color) {
        let (x, y, w, h) = self.px_rect(x, y, w, h);
        let r = self.px(r);
        if w <= 0 || h <= 0 {
            return;
        }
        let r = r.min(w / 2).min(h / 2).max(0);
        if r == 0 {
            return;
        }
        let fallback = self.themed_color(fallback);
        let rf = r as f32;
        for corner in 0..4 {
            let (ox, oy, cx, cy) = match corner {
                0 => (x, y, x + r, y + r),
                1 => (x + w - r, y, x + w - r, y + r),
                2 => (x, y + h - r, x + r, y + h - r),
                _ => (x + w - r, y + h - r, x + w - r, y + h - r),
            };
            for py in oy..oy + r {
                for px in ox..ox + r {
                    let mut inside = 0;
                    for sy_sample in 0..4 {
                        for sx_sample in 0..4 {
                            let fx = px as f32 + (sx_sample as f32 + 0.5) / 4.0 - cx as f32;
                            let fy = py as f32 + (sy_sample as f32 + 0.5) / 4.0 - cy as f32;
                            if fx * fx + fy * fy <= rf * rf {
                                inside += 1;
                            }
                        }
                    }
                    let outside = 16 - inside;
                    if outside == 0 || px < 0 || py < 0 {
                        continue;
                    }
                    let edge_x = if corner == 0 || corner == 2 {
                        x - 1
                    } else {
                        x + w
                    };
                    let edge_y = if corner < 2 { y - 1 } else { y + h };
                    let horizontal = (edge_x >= 0)
                        .then(|| self.fb.get_pixel(edge_x as u32, py as u32))
                        .flatten();
                    let vertical = (edge_y >= 0)
                        .then(|| self.fb.get_pixel(px as u32, edge_y as u32))
                        .flatten();
                    let under = match (horizontal, vertical) {
                        (Some(a), Some(b)) => Color::rgb(
                            ((u16::from(a.r) + u16::from(b.r)) / 2) as u8,
                            ((u16::from(a.g) + u16::from(b.g)) / 2) as u8,
                            ((u16::from(a.b) + u16::from(b.b)) / 2) as u8,
                        ),
                        (Some(a), None) | (None, Some(a)) => a,
                        (None, None) => fallback,
                    };
                    if let Some(cur) = self.fb.get_pixel(px as u32, py as u32) {
                        let over =
                            Color::rgba(under.r, under.g, under.b, (outside * 255 / 16) as u8);
                        self.fb
                            .set_pixel(px as u32, py as u32, over.blend_over(cur));
                    }
                }
            }
        }
    }

    // ---- icons ----------------------------------------------------------
    /// Draws an icon inside an `s`×`s` box. `bg` is the surface behind it (used for cut-outs).
    pub fn icon(&mut self, ic: Icon, x: i32, y: i32, s: i32, c: Color, bg: Color) {
        let k = s as f32 / 20.0;
        let (xf, yf) = (x as f32, y as f32);
        let px = |a: f32| xf + a * k;
        let py = |b: f32| yf + b * k;
        let pt = |a: f32, b: f32| (px(a), py(b));
        let ix = |a: f32| (xf + a * k).round() as i32;
        let iy = |b: f32| (yf + b * k).round() as i32;
        let iw = |v: f32| ((v * k).round() as i32).max(1);
        match ic {
            Icon::Library => {
                for (a, b) in [(2.0, 2.0), (11.0, 2.0), (2.0, 11.0), (11.0, 11.0)] {
                    self.rrect(ix(a), iy(b), iw(7.0), iw(7.0), iw(2.0), c);
                }
            }
            Icon::Gem => {
                self.poly(
                    &[
                        pt(5.0, 2.5),
                        pt(15.0, 2.5),
                        pt(17.5, 7.5),
                        pt(10.0, 17.5),
                        pt(2.5, 7.5),
                    ],
                    c,
                );
                self.poly(
                    &[pt(5.0, 2.5), pt(10.0, 7.5), pt(2.5, 7.5)],
                    alpha(Color::WHITE, 70),
                );
                self.poly(
                    &[pt(15.0, 2.5), pt(10.0, 7.5), pt(17.5, 7.5)],
                    alpha(Color::BLACK, 40),
                );
            }
            Icon::Gear => {
                // Build the gear from a circular annulus with eight evenly spaced
                // rounded lobes. The circular root profile is the foundation;
                // each tooth grows radially from it instead of coming from a
                // rotated square or a collection of rectangular blocks.
                let mut gear = Vec::with_capacity(240);
                for step in 0..240 {
                    let angle_deg = step as f32 * 1.5 - 90.0;
                    let sector_angle = (angle_deg + 22.5).rem_euclid(45.0) - 22.5;
                    let distance = sector_angle.abs();

                    // Rounded shoulders blend each tooth smoothly into the
                    // circular body, with a short gently flattened crown.
                    let tooth = if distance <= 8.0 {
                        1.0
                    } else if distance >= 16.0 {
                        0.0
                    } else {
                        let t = (distance - 8.0) / 8.0;
                        1.0 - (t * t * (3.0 - 2.0 * t))
                    };
                    let radius = 7.15 + tooth * 1.75;
                    let angle = angle_deg.to_radians();
                    gear.push(pt(10.0 + angle.cos() * radius, 10.0 + angle.sin() * radius));
                }

                // Subtle depth follows the same rounded circular silhouette.
                let shadow: Vec<(f32, f32)> = gear.iter().map(|&(x, y)| (x, y + 0.35)).collect();
                self.poly(&shadow, Color::rgba(0x28, 0x16, 0x45, 125));
                self.poly(&gear, c);

                // A single clean circular cut-out: no bright inner ring or hub.
                self.circle(ix(10.0), iy(10.0), iw(3.35), bg);
            }
            Icon::Search => {
                self.circle(ix(8.5), iy(8.5), iw(6.5), c);
                self.circle(ix(8.5), iy(8.5), iw(4.6), bg);
                self.poly(
                    &[
                        pt(12.6, 14.0),
                        pt(14.0, 12.6),
                        pt(18.6, 17.2),
                        pt(17.2, 18.6),
                    ],
                    c,
                );
            }
            Icon::Refresh => {
                // Open circular arrow: a 290-degree clockwise arc with a
                // triangular head. Drawn as short overlapping quads so no
                // background colour is needed (works on any surface).
                let (cx, cy, r, half) = (10.0_f32, 10.0_f32, 6.4_f32, 1.0_f32);
                let (start, sweep, steps) = (20.0_f32, 290.0_f32, 36);
                let at = |deg: f32, rad: f32| {
                    let t = deg.to_radians();
                    pt(cx + rad * t.cos(), cy + rad * t.sin())
                };
                let step = sweep / steps as f32;
                for i in 0..steps {
                    let a0 = start + step * i as f32;
                    let a1 = a0 + step * 1.35;
                    self.poly(
                        &[
                            at(a0, r + half),
                            at(a1, r + half),
                            at(a1, r - half),
                            at(a0, r - half),
                        ],
                        c,
                    );
                }
                let end = (start + sweep).to_radians();
                let (tx, ty) = (-end.sin(), end.cos());
                let (nx, ny) = (end.cos(), end.sin());
                let (ex, ey) = (cx + r * nx, cy + r * ny);
                self.poly(
                    &[
                        pt(ex + nx * 3.4, ey + ny * 3.4),
                        pt(ex + tx * 3.8, ey + ty * 3.8),
                        pt(ex - nx * 3.4, ey - ny * 3.4),
                    ],
                    c,
                );
            }
            Icon::Play => {
                self.poly(&[pt(6.0, 3.0), pt(16.8, 10.0), pt(6.0, 17.0)], c);
            }
            Icon::Back => {
                self.poly(
                    &[
                        pt(12.5, 3.0),
                        pt(14.2, 4.7),
                        pt(8.9, 10.0),
                        pt(14.2, 15.3),
                        pt(12.5, 17.0),
                        pt(5.5, 10.0),
                    ],
                    c,
                );
            }
            Icon::Folder => {
                self.rrect(ix(2.0), iy(3.5), iw(7.5), iw(5.0), iw(1.5), c);
                self.rrect(ix(2.0), iy(6.0), iw(16.0), iw(11.0), iw(2.0), c);
            }
            Icon::Check => {
                self.poly(
                    &[
                        pt(3.0, 10.5),
                        pt(5.0, 8.5),
                        pt(8.2, 11.7),
                        pt(15.0, 4.8),
                        pt(17.0, 6.8),
                        pt(8.2, 15.7),
                    ],
                    c,
                );
            }
            Icon::Alert => {
                self.poly(&[pt(10.0, 2.0), pt(18.8, 17.2), pt(1.2, 17.2)], c);
                self.rrect(ix(9.0), iy(7.2), iw(2.0), iw(5.2), iw(1.0), bg);
                self.circle(ix(10.0), iy(14.5), iw(1.2), bg);
            }
            Icon::Close => {
                self.poly(
                    &[pt(4.0, 5.4), pt(5.4, 4.0), pt(16.0, 14.6), pt(14.6, 16.0)],
                    c,
                );
                self.poly(
                    &[pt(14.6, 4.0), pt(16.0, 5.4), pt(5.4, 16.0), pt(4.0, 14.6)],
                    c,
                );
            }
            Icon::AddFriend => {
                self.circle(ix(8.0), iy(6.2), iw(3.3), c);
                self.rrect(ix(2.0), iy(11.2), iw(12.0), iw(6.6), iw(3.2), c);
                self.rrect(ix(15.0), iy(5.4), iw(2.0), iw(8.0), iw(1.0), c);
                self.rrect(ix(12.0), iy(8.4), iw(8.0), iw(2.0), iw(1.0), c);
            }
            Icon::Trash => {
                self.rrect(ix(7.5), iy(2.0), iw(5.0), iw(2.5), iw(1.0), c);
                self.rrect(ix(3.0), iy(4.0), iw(14.0), iw(2.2), iw(1.0), c);
                self.rrect(ix(4.8), iy(7.0), iw(10.4), iw(10.5), iw(2.0), c);
                self.rrect(ix(7.6), iy(9.2), iw(1.4), iw(5.6), iw(0.7), bg);
                self.rrect(ix(11.0), iy(9.2), iw(1.4), iw(5.6), iw(0.7), bg);
            }
            Icon::Image => {
                self.rrect(ix(1.5), iy(3.0), iw(17.0), iw(14.0), iw(2.5), c);
                self.rrect(ix(3.2), iy(4.7), iw(13.6), iw(10.6), iw(1.2), bg);
                self.circle(ix(7.0), iy(8.4), iw(1.7), c);
                self.poly(
                    &[
                        pt(3.6, 15.0),
                        pt(8.6, 10.4),
                        pt(11.6, 13.2),
                        pt(13.6, 11.4),
                        pt(16.4, 15.0),
                    ],
                    c,
                );
            }
            Icon::Edit => {
                self.poly(
                    &[
                        pt(2.5, 17.5),
                        pt(3.4, 13.2),
                        pt(13.6, 3.0),
                        pt(17.0, 6.4),
                        pt(6.8, 16.6),
                    ],
                    c,
                );
            }
            Icon::Sliders => {
                for (b, knob) in [(5.5, 13.0), (14.5, 7.0)] {
                    self.rrect(ix(2.0), iy(b - 1.0), iw(16.0), iw(2.0), iw(1.0), c);
                    self.circle(ix(knob), iy(b), iw(3.5), c);
                    self.circle(ix(knob), iy(b), iw(1.5), bg);
                }
            }
            Icon::Contrast => {
                self.circle(ix(10.0), iy(10.0), iw(8.0), c);
                self.circle(ix(10.0), iy(10.0), iw(6.0), bg);
                self.poly(
                    &[
                        pt(10.0, 3.0),
                        pt(15.0, 5.0),
                        pt(17.0, 10.0),
                        pt(15.0, 15.0),
                        pt(10.0, 17.0),
                    ],
                    c,
                );
            }
            Icon::Bag => {
                // Smooth open semicircular handle, built from evenly spaced
                // segments so its curvature remains consistent at every size.
                let (cx, cy, radius, half_width) = (10.0_f32, 7.5_f32, 4.5_f32, 0.9_f32);
                let steps = 20;
                let mut previous: Option<((f32, f32), (f32, f32))> = None;
                for step in 0..=steps {
                    let angle = (180.0 + 180.0 * step as f32 / steps as f32).to_radians();
                    let (nx, ny) = (angle.cos(), angle.sin());
                    let center = (cx + radius * nx, cy + radius * ny);
                    let current = (
                        (center.0 + nx * half_width, center.1 + ny * half_width),
                        (center.0 - nx * half_width, center.1 - ny * half_width),
                    );
                    if let Some((before_outer, before_inner)) = previous {
                        self.poly(
                            &[
                                pt(before_outer.0, before_outer.1),
                                pt(current.0 .0, current.0 .1),
                                pt(current.1 .0, current.1 .1),
                                pt(before_inner.0, before_inner.1),
                            ],
                            c,
                        );
                    }
                    previous = Some(current);
                }

                // The bag body masks the lower ends for a clean, seamless join.
                self.rrect(ix(3.0), iy(6.5), iw(14.0), iw(11.5), iw(2.5), c);
            }
            Icon::Bell => {
                // Bell: knob, domed flared body, rim and clapper.
                self.circle(ix(10.0), iy(2.9), iw(1.3), c);
                self.circle(ix(10.0), iy(8.2), iw(4.8), c);
                self.poly(
                    &[pt(5.2, 8.2), pt(14.8, 8.2), pt(16.4, 14.0), pt(3.6, 14.0)],
                    c,
                );
                self.rrect(ix(2.6), iy(13.4), iw(14.8), iw(2.4), iw(1.2), c);
                self.circle(ix(10.0), iy(17.6), iw(1.7), c);
            }
            Icon::Info => {
                self.circle(ix(10.0), iy(10.0), iw(8.0), c);
                self.circle(ix(10.0), iy(6.4), iw(1.3), bg);
                self.rrect(ix(9.0), iy(9.0), iw(2.0), iw(6.0), iw(1.0), bg);
            }
        }
    }

    // ---- text ---------------------------------------------------------
    pub fn width(&mut self, s: &str, size: f32, w: W) -> f32 {
        let translated = crate::locale::translate(s, self.locale);
        let font = self.fonts.get(w);
        draw_text(
            &mut self.scratch,
            font,
            &translated,
            Point::new(0, 0),
            size,
            Color::WHITE,
        )
        .width
    }

    /// Draws one line inside a line box of height `lh` starting at `y`.
    #[allow(clippy::too_many_arguments)] // Explicit drawing geometry is intentional in this low-level painter API.
    pub fn text(&mut self, x: i32, y: i32, lh: i32, s: &str, size: f32, w: W, c: Color) -> f32 {
        let translated = crate::locale::translate(s, self.locale);
        let s = translated.as_str();
        let baseline = y as f32 + (lh as f32 - 1.21 * size) / 2.0 + 0.969 * size;
        let (x, baseline, size) = (self.px(x), self.px(baseline.round() as i32), self.pf(size));
        let font = self.fonts.get(w);
        let c = self.themed_color(c);
        draw_text(&mut self.fb, font, s, Point::new(x, baseline), size, c).width / self.scale
    }

    #[allow(clippy::too_many_arguments)] // Explicit drawing geometry is intentional in this low-level painter API.
    pub fn text_right(&mut self, right: i32, y: i32, lh: i32, s: &str, size: f32, w: W, c: Color) {
        let tw = self.width(s, size, w);
        self.text(right - tw.round() as i32, y, lh, s, size, w, c);
    }

    /// Centres one line horizontally inside [x, x + w).
    #[allow(clippy::too_many_arguments)] // Explicit drawing geometry is intentional in this low-level painter API.
    pub fn text_center(
        &mut self,
        x: i32,
        w: i32,
        y: i32,
        lh: i32,
        s: &str,
        size: f32,
        wt: W,
        c: Color,
    ) {
        let tw = self.width(s, size, wt).round() as i32;
        self.text(x + (w - tw) / 2, y, lh, s, size, wt, c);
    }

    /// Shortens `s` with an ellipsis so it fits in `max_w` pixels.
    pub fn ellipsize(&mut self, s: &str, size: f32, w: W, max_w: i32) -> String {
        let translated = crate::locale::translate(s, self.locale);
        if self.width(&translated, size, w) <= max_w as f32 {
            return translated;
        }
        let chars: Vec<char> = translated.chars().collect();
        let (mut lo, mut hi) = (0usize, chars.len());
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            let candidate: String = chars[..mid].iter().collect::<String>() + "…";
            if self.width(&candidate, size, w) <= max_w as f32 {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        chars[..lo].iter().collect::<String>().trim_end().to_owned() + "…"
    }

    /// Shortens the middle of a path so both its root and file name stay visible.
    pub fn ellipsize_path(&mut self, s: &str, size: f32, w: W, max_w: i32) -> String {
        if self.width(s, size, w) <= max_w as f32 {
            return s.to_owned();
        }
        let chars: Vec<char> = s.chars().collect();
        let n = chars.len();
        let (mut keep, mut best) = (2usize, String::from("…"));
        while keep < n {
            let tail = keep * 2 / 3;
            let head = keep - tail;
            let candidate = chars[..head].iter().collect::<String>()
                + "…"
                + &chars[n - tail..].iter().collect::<String>();
            if self.width(&candidate, size, w) > max_w as f32 {
                break;
            }
            best = candidate;
            keep += 2;
        }
        best
    }

    /// One line, ellipsized to `max_w`. Returns the drawn width.
    #[allow(clippy::too_many_arguments)]
    pub fn text_fit(
        &mut self,
        x: i32,
        y: i32,
        lh: i32,
        s: &str,
        size: f32,
        w: W,
        c: Color,
        max_w: i32,
    ) -> f32 {
        let fitted = self.ellipsize(s, size, w, max_w);
        self.text(x, y, lh, &fitted, size, w, c)
    }

    pub fn wrap(&mut self, s: &str, size: f32, w: W, max_w: i32) -> Vec<String> {
        let translated = crate::locale::translate(s, self.locale);
        let mut lines = Vec::new();
        let mut cur = String::new();
        for word in translated.split_whitespace() {
            let trial = if cur.is_empty() {
                word.to_string()
            } else {
                format!("{cur} {word}")
            };
            if !cur.is_empty() && self.width(&trial, size, w) > max_w as f32 {
                lines.push(std::mem::take(&mut cur));
                cur = word.to_string();
            } else {
                cur = trial;
            }
        }
        if !cur.is_empty() {
            lines.push(cur);
        }
        lines
    }

    /// Draws wrapped text and returns its height. The last visible line is
    /// ellipsized when the text does not fit in `max_lines`.
    #[allow(clippy::too_many_arguments)]
    pub fn paragraph(
        &mut self,
        x: i32,
        y: i32,
        max_w: i32,
        lh: i32,
        s: &str,
        size: f32,
        w: W,
        c: Color,
        max_lines: usize,
    ) -> i32 {
        let lines = self.wrap(s, size, w, max_w);
        let n = lines.len().min(max_lines);
        for (i, line) in lines.iter().take(n).enumerate() {
            let is_last_cut = i + 1 == n && lines.len() > n;
            if is_last_cut {
                let tail = format!("{line} …");
                let fitted = self.ellipsize(&tail, size, w, max_w);
                self.text(x, y + i as i32 * lh, lh, &fitted, size, w, c);
            } else {
                self.text(x, y + i as i32 * lh, lh, line, size, w, c);
            }
        }
        n as i32 * lh
    }

    /// Height `paragraph` would use, without drawing.
    pub fn paragraph_height(
        &mut self,
        max_w: i32,
        lh: i32,
        s: &str,
        size: f32,
        w: W,
        max_lines: usize,
    ) -> i32 {
        self.wrap(s, size, w, max_w).len().min(max_lines) as i32 * lh
    }
}

/// Writes the top `height` rows of a framebuffer as an RGB PNG.
pub fn save_png(
    fb: &Framebuffer,
    height: u32,
    path: &std::path::Path,
) -> Result<(), Box<dyn std::error::Error>> {
    let (w, h) = (fb.width(), height.min(fb.height()));
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for px in fb.pixels().iter().take((w * h) as usize) {
        rgb.extend_from_slice(&[px.r, px.g, px.b]);
    }
    let mut enc = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(path)?), w, h);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()?.write_image_data(&rgb)?;
    Ok(())
}

/// Separable box blur of a rectangle (two passes), used behind modal dialogs.
/// Coordinates are physical pixels; the rectangle is clipped to the framebuffer.
pub fn fb_box_blur(fb: &mut Framebuffer, x: i32, y: i32, w: i32, h: i32, radius: i32) {
    let (fw, fh) = (fb.width() as i32, fb.height() as i32);
    let (x0, y0) = (x.max(0), y.max(0));
    let (x1, y1) = ((x + w).min(fw), (y + h).min(fh));
    if x1 - x0 < 3 || y1 - y0 < 3 || radius < 1 {
        return;
    }
    let (bw, bh) = ((x1 - x0) as usize, (y1 - y0) as usize);
    let r = radius as usize;
    let stride = fw as usize;
    let mut tmp = vec![[0u8; 3]; bw * bh];
    let px = fb.pixels_mut();
    // Horizontal pass into tmp.
    for row in 0..bh {
        let base = (y0 as usize + row) * stride + x0 as usize;
        let (mut sr, mut sg, mut sb, mut n) = (0u32, 0u32, 0u32, 0u32);
        for col in 0..r.min(bw) {
            let c = px[base + col];
            sr += c.r as u32;
            sg += c.g as u32;
            sb += c.b as u32;
            n += 1;
        }
        for col in 0..bw {
            if col + r < bw {
                let c = px[base + col + r];
                sr += c.r as u32;
                sg += c.g as u32;
                sb += c.b as u32;
                n += 1;
            }
            if col > r {
                let c = px[base + col - r - 1];
                sr -= c.r as u32;
                sg -= c.g as u32;
                sb -= c.b as u32;
                n -= 1;
            }
            tmp[row * bw + col] = [(sr / n) as u8, (sg / n) as u8, (sb / n) as u8];
        }
    }
    // Vertical pass back into the framebuffer.
    for col in 0..bw {
        let (mut sr, mut sg, mut sb, mut n) = (0u32, 0u32, 0u32, 0u32);
        for row in 0..r.min(bh) {
            let c = tmp[row * bw + col];
            sr += c[0] as u32;
            sg += c[1] as u32;
            sb += c[2] as u32;
            n += 1;
        }
        for row in 0..bh {
            if row + r < bh {
                let c = tmp[(row + r) * bw + col];
                sr += c[0] as u32;
                sg += c[1] as u32;
                sb += c[2] as u32;
                n += 1;
            }
            if row > r {
                let c = tmp[(row - r - 1) * bw + col];
                sr -= c[0] as u32;
                sg -= c[1] as u32;
                sb -= c[2] as u32;
                n -= 1;
            }
            px[(y0 as usize + row) * stride + x0 as usize + col] =
                Color::rgb((sr / n) as u8, (sg / n) as u8, (sb / n) as u8);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rectangle_edges_stay_aligned_at_fractional_scale() {
        let (x, y, w, h) = Painter::scaled_rect(1.58, 10, 10, 100, 44);
        let px = |value: i32| (value as f32 * 1.58).round() as i32;
        assert_eq!((x, y), (16, 16));
        assert_eq!((w, h), (158, 69));
        assert_eq!(x + w, px(110));
        assert_eq!(y + h, px(54));
    }

    #[test]
    fn placeholder_colours_are_stable_and_name_dependent() {
        assert_eq!(placeholder_colors("Hades"), placeholder_colors("  hades "));
        assert_ne!(placeholder_colors("Hades"), placeholder_colors("Celeste"));
    }

    #[test]
    fn hsl_primary_hues_round_trip() {
        let red = hsl(0.0, 1.0, 0.5);
        assert_eq!((red.r, red.g, red.b), (255, 0, 0));
        let green = hsl(120.0, 1.0, 0.5);
        assert_eq!((green.r, green.g, green.b), (0, 255, 0));
    }
}
