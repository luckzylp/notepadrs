//! Window chrome policy shared by all platforms.
//!
//! NotepadRS draws its own title bar (no native decorations) so the window looks and
//! behaves the same on Windows, Linux and macOS. Two platform conventions are still
//! followed automatically:
//!
//! * **Window button placement** — on Linux the user's desktop decides where the
//!   minimize / maximize / close buttons live. GNOME (including GNOME on Wayland)
//!   stores this in `org.gnome.desktop.wm.preferences button-layout`, e.g.
//!   `appmenu:minimize,maximize,close` (right) or `close,minimize,maximize:` (left).
//!   The layout is parsed and the buttons are drawn on the requested side in the
//!   requested order. `NOTEPADRS_BUTTON_LAYOUT` overrides detection (also used by tests).
//! * **Rounded window corners** — handled natively on Windows 11 (DWM) and by
//!   transparent compositing on GPU backends everywhere else, plus the CPU backend's
//!   ARGB composite path on Linux Wayland (see `render::run`).

/// A window control drawn in the self-drawn title bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WindowButton {
    Minimize,
    Maximize,
    Close,
}

impl WindowButton {
    pub fn label(self) -> &'static str {
        match self {
            WindowButton::Minimize => "Minimize",
            WindowButton::Maximize => "Maximize",
            WindowButton::Close => "Close",
        }
    }
}

/// Visual style of the window control buttons.
///
/// * `Standard` — rectangular title-bar buttons with a line glyph (Windows / KDE / XFCE).
/// * `TrafficLights` — macOS/Chrome-style coloured circles used automatically on GNOME
///   sessions (red close, yellow minimize, green maximize/restore). Matching Chrome on
///   Linux Wayland GNOME under a GTK theme that draws coloured titlebar buttons, the
///   circles have no glyph at rest, reveal their glyph on hover/press, brighten on
///   hover, darken while pressed and turn neutral when the window is unfocused.
///
/// Placement is still controlled by [`ButtonLayout`] (so GNOME's left/right button
/// setting keeps working); `NOTEPADRS_BUTTON_STYLE=traffic|standard` overrides detection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowButtonStyle {
    Standard,
    TrafficLights,
}

impl Default for WindowButtonStyle {
    fn default() -> Self {
        Self::current()
    }
}

impl WindowButtonStyle {
    /// Width of one button slot in the title bar.
    pub fn slot_width(self) -> f32 {
        match self {
            WindowButtonStyle::Standard => 46.0,
            WindowButtonStyle::TrafficLights => 28.0,
        }
    }

    /// Pure precedence helper: explicit environment override, else traffic lights when
    /// running on GNOME, else the standard rectangle style.
    pub fn resolve(env_override: Option<&str>, gnome: bool) -> Self {
        if let Some(v) = env_override {
            let v = v.trim().to_ascii_lowercase();
            if matches!(
                v.as_str(),
                "traffic" | "traffic-lights" | "traffic_lights" | "mac"
            ) {
                return WindowButtonStyle::TrafficLights;
            }
            if matches!(v.as_str(), "standard" | "default" | "windows") {
                return WindowButtonStyle::Standard;
            }
        }
        if gnome {
            WindowButtonStyle::TrafficLights
        } else {
            WindowButtonStyle::Standard
        }
    }

    /// Resolve the style for this process (honours `NOTEPADRS_BUTTON_STYLE`).
    pub fn current() -> Self {
        Self::resolve(
            std::env::var("NOTEPADRS_BUTTON_STYLE").ok().as_deref(),
            on_gnome_session(),
        )
    }
}

/// Default rounded-corner radius in logical pixels (outside GNOME Wayland).
pub const CORNER_RADIUS_DEFAULT: f32 = 10.0;
/// Rounded-corner radius used on Linux Wayland GNOME, matching GNOME/Chrome (12 px).
pub const CORNER_RADIUS_GNOME_WAYLAND: f32 = 12.0;

/// True when the session is a Wayland session (Linux only).
pub fn on_wayland_session() -> bool {
    #[cfg(target_os = "linux")]
    {
        if let Ok(v) = std::env::var("XDG_SESSION_TYPE") {
            if v.eq_ignore_ascii_case("wayland") {
                return true;
            }
        }
        std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// True when running on GNOME under Wayland (the Chrome-aligned chrome target).
pub fn on_wayland_gnome_session() -> bool {
    on_wayland_session() && on_gnome_session()
}

/// Pure corner-radius policy for the frameless window.
///
/// Linux Wayland GNOME displays 12 px corners like Chrome/GNOME; other platforms keep
/// 10 px. Corners are square when rounding is disabled or while the window is maximized.
pub fn window_corner_radius(rounded: bool, maximized: bool, wayland_gnome: bool) -> f32 {
    if !rounded || maximized {
        0.0
    } else if wayland_gnome {
        CORNER_RADIUS_GNOME_WAYLAND
    } else {
        CORNER_RADIUS_DEFAULT
    }
}

/// Corner radius for the current session (see [`window_corner_radius`]).
pub fn current_corner_radius(rounded: bool, maximized: bool) -> f32 {
    window_corner_radius(rounded, maximized, on_wayland_gnome_session())
}

/// True when the session is GNOME (or a GNOME-derived shell such as Ubuntu, Pop!,
/// Budgie or Pantheon) whose window controls use the traffic-light style here.
pub fn on_gnome_session() -> bool {
    #[cfg(target_os = "linux")]
    {
        on_gnome()
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// Which window buttons sit on the left and right side of the title bar, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ButtonLayout {
    pub left: Vec<WindowButton>,
    pub right: Vec<WindowButton>,
}

impl Default for ButtonLayout {
    fn default() -> Self {
        Self::default_for_platform()
    }
}

impl ButtonLayout {
    /// Buttons requested on either side (for layout width calculations).
    pub fn count(&self) -> usize {
        self.left.len() + self.right.len()
    }

    pub fn is_empty(&self) -> bool {
        self.left.is_empty() && self.right.is_empty()
    }

    /// Parse a `button-layout` specification.
    ///
    /// Format: `left:right` where each side is a comma separated list of
    /// `close`, `minimize`, `maximize`. GNOME also uses decorative tokens such as
    /// `appmenu`, `icon`, `menu`, `spacer` which are ignored. A specification without
    /// a colon is treated as the right-hand side.
    pub fn parse(spec: &str) -> Self {
        let (left_s, right_s) = match spec.split_once(':') {
            Some((l, r)) => (l, r),
            None => ("", spec),
        };
        Self {
            left: parse_side(left_s),
            right: parse_side(right_s),
        }
    }

    /// Conventional layout for the current operating system (ignoring desktop settings).
    pub fn default_for_platform() -> Self {
        #[cfg(target_os = "macos")]
        {
            Self {
                left: vec![
                    WindowButton::Close,
                    WindowButton::Minimize,
                    WindowButton::Maximize,
                ],
                right: Vec::new(),
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            Self {
                left: Vec::new(),
                right: vec![
                    WindowButton::Minimize,
                    WindowButton::Maximize,
                    WindowButton::Close,
                ],
            }
        }
    }

    /// Resolve the layout from the user setting, the environment override, or live
    /// platform detection (in that order of precedence). `"auto"` / empty means detect.
    pub fn resolve(setting: &str) -> Self {
        let env = std::env::var("NOTEPADRS_BUTTON_LAYOUT").ok();
        if let Some(l) = Self::choose(setting, env.as_deref()) {
            return l;
        }
        Self::detect()
    }

    /// Pure precedence helper: explicit setting > environment override > `None`
    /// (meaning "detect from the desktop").
    pub fn choose(setting: &str, env_override: Option<&str>) -> Option<Self> {
        for candidate in [Some(setting), env_override].into_iter().flatten() {
            let c = candidate.trim();
            if c.is_empty() || c.eq_ignore_ascii_case("auto") {
                continue;
            }
            let layout = Self::parse(c);
            if !layout.is_empty() {
                return Some(layout);
            }
        }
        None
    }

    /// Detect the desktop's preferred button placement.
    pub fn detect() -> Self {
        #[cfg(target_os = "linux")]
        {
            if let Some(l) = gnome_button_layout() {
                return l;
            }
            if on_gnome() {
                // GNOME's own default when gsettings is unavailable.
                return Self::parse("appmenu:close");
            }
            Self::default_for_platform()
        }
        #[cfg(not(target_os = "linux"))]
        {
            Self::default_for_platform()
        }
    }
}

fn parse_side(side: &str) -> Vec<WindowButton> {
    let mut out = Vec::new();
    for tok in side.split(',') {
        let b = match tok.trim() {
            "close" => WindowButton::Close,
            "minimize" => WindowButton::Minimize,
            "maximize" | "restore" => WindowButton::Maximize,
            _ => continue,
        };
        if !out.contains(&b) {
            out.push(b);
        }
    }
    out
}

/// True when the session looks like GNOME (or a GNOME-derived shell that follows
/// `org.gnome.desktop.wm.preferences button-layout`).
#[cfg(target_os = "linux")]
fn on_gnome() -> bool {
    const KEYS: [&str; 3] = [
        "XDG_CURRENT_DESKTOP",
        "XDG_SESSION_DESKTOP",
        "DESKTOP_SESSION",
    ];
    for key in KEYS {
        if let Ok(v) = std::env::var(key) {
            let v = v.to_ascii_lowercase();
            if ["gnome", "ubuntu", "unity", "pantheon", "budgie", "pop"]
                .iter()
                .any(|n| v.contains(n))
            {
                return true;
            }
        }
    }
    false
}

/// Ask GNOME (via `gsettings`) where the window buttons should be. Works on both
/// GNOME Wayland and X11 sessions because the setting is stored in dconf.
#[cfg(target_os = "linux")]
fn gnome_button_layout() -> Option<ButtonLayout> {
    use std::process::{Command, Stdio};
    // Try directly when running on GNOME; on other desktops gsettings still works if
    // the GNOME schemas are installed, but the value would not reflect the active DE.
    if !on_gnome() {
        return None;
    }
    let out = Command::new("gsettings")
        .args(["get", "org.gnome.desktop.wm.preferences", "button-layout"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    parse_gsettings_layout(&String::from_utf8_lossy(&out.stdout))
}

/// Parse the stdout of `gsettings get … button-layout`, e.g. `'appmenu:close'`.
pub fn parse_gsettings_layout(stdout: &str) -> Option<ButtonLayout> {
    let trimmed = stdout.trim().trim_matches('\'').trim();
    if trimmed.is_empty() {
        return None;
    }
    let layout = ButtonLayout::parse(trimmed);
    // A layout with no recognised buttons (e.g. schema error text) is not usable.
    if layout.is_empty() {
        return None;
    }
    Some(layout)
}

/// Apply native window-chrome tweaks for the given window.
///
/// On Windows 11 this asks DWM for rounded window corners (and removes the 1 px
/// DWM border that DWM draws around undecorated windows). On other platforms the
/// corners are produced by transparent compositing in the renderer instead.
///
/// Must be called after the window exists. `rounded` false disables rounding.
pub fn apply_native_chrome(window: &winit::window::Window, rounded: bool) {
    #[cfg(target_os = "windows")]
    {
        use raw_window_handle_win::hwnd_of;
        if let Some(hwnd) = hwnd_of(window) {
            windows::apply_dwm(hwnd, rounded);
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (window, rounded);
    }
}

#[cfg(not(target_os = "windows"))]
use winit as _;

#[cfg(target_os = "windows")]
mod raw_window_handle_win {
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    pub fn hwnd_of(window: &winit::window::Window) -> Option<*mut core::ffi::c_void> {
        let handle = window.window_handle().ok()?;
        match handle.as_raw() {
            RawWindowHandle::Win32(h) => Some(h.hwnd.get() as *mut core::ffi::c_void),
            _ => None,
        }
    }
}

#[cfg(target_os = "windows")]
mod windows {
    use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;

    const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
    const DWMWA_BORDER_COLOR: u32 = 34;
    const DWMWCP_ROUND: i32 = 2;
    const DWMWCP_DONOTROUND: i32 = 1;
    const DWMWA_COLOR_NONE: u32 = 0xFFFF_FFFE;

    pub fn apply_dwm(hwnd: *mut core::ffi::c_void, rounded: bool) {
        unsafe {
            let pref: i32 = if rounded {
                DWMWCP_ROUND
            } else {
                DWMWCP_DONOTROUND
            };
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &pref as *const i32 as *const core::ffi::c_void,
                std::mem::size_of::<i32>() as u32,
            );
            // Hide the thin default frame DWM adds around undecorated windows.
            let none: u32 = DWMWA_COLOR_NONE;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR,
                &none as *const u32 as *const core::ffi::c_void,
                std::mem::size_of::<u32>() as u32,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_gnome_right_layout() {
        let l = ButtonLayout::parse("appmenu:minimize,maximize,close");
        assert!(l.left.is_empty());
        assert_eq!(
            l.right,
            vec![
                WindowButton::Minimize,
                WindowButton::Maximize,
                WindowButton::Close
            ]
        );
    }

    #[test]
    fn parses_left_layout_and_ignores_decorations() {
        let l = ButtonLayout::parse("close,minimize,maximize:icon:appmenu");
        assert_eq!(
            l.left,
            vec![
                WindowButton::Close,
                WindowButton::Minimize,
                WindowButton::Maximize
            ]
        );
        assert!(l.right.is_empty());
    }

    #[test]
    fn parses_close_only_gnome_default() {
        let l = ButtonLayout::parse("appmenu:close");
        assert!(l.left.is_empty());
        assert_eq!(l.right, vec![WindowButton::Close]);
    }

    #[test]
    fn parses_unknown_tokens_and_duplicates() {
        let l = ButtonLayout::parse("spacer,close,bogus,close:minimize");
        assert_eq!(l.left, vec![WindowButton::Close]);
        assert_eq!(l.right, vec![WindowButton::Minimize]);
    }

    #[test]
    fn parses_no_colon_as_right_side() {
        let l = ButtonLayout::parse("minimize,maximize,close");
        assert!(l.left.is_empty());
        assert_eq!(l.right.len(), 3);
    }

    #[test]
    fn gsettings_stdout_parsing() {
        let l = parse_gsettings_layout("'appmenu:minimize,maximize,close'\n").unwrap();
        assert_eq!(l.right.len(), 3);
        let l = parse_gsettings_layout("'close,minimize,maximize:'\n").unwrap();
        assert_eq!(l.left.len(), 3);
        assert!(parse_gsettings_layout("").is_none());
        assert!(parse_gsettings_layout("No schemas installed").is_none());
    }

    #[test]
    fn precedence_setting_then_env() {
        // Setting wins over env.
        let l = ButtonLayout::choose(":close", Some(":minimize,maximize,close")).unwrap();
        assert_eq!(l.right, vec![WindowButton::Close]);
        // "auto" falls back to env.
        let l = ButtonLayout::choose("auto", Some("close,minimize,maximize:")).unwrap();
        assert_eq!(l.left.len(), 3);
        // Empty setting falls back to env.
        let l = ButtonLayout::choose("", Some(":close")).unwrap();
        assert_eq!(l.right, vec![WindowButton::Close]);
        // Both auto → None (detect).
        assert!(ButtonLayout::choose("auto", Some("")).is_none());
        assert!(ButtonLayout::choose("  ", None).is_none());
    }

    #[test]
    fn button_style_prefers_env_override_then_gnome() {
        use WindowButtonStyle::*;
        assert_eq!(WindowButtonStyle::resolve(None, true), TrafficLights);
        assert_eq!(WindowButtonStyle::resolve(None, false), Standard);
        assert_eq!(WindowButtonStyle::resolve(Some("standard"), true), Standard);
        assert_eq!(
            WindowButtonStyle::resolve(Some("traffic"), false),
            TrafficLights
        );
        assert_eq!(
            WindowButtonStyle::resolve(Some("bogus"), true),
            TrafficLights
        );
        assert!(TrafficLights.slot_width() < Standard.slot_width());
    }

    #[test]
    fn corner_radius_is_12_on_wayland_gnome_and_square_when_maximized() {
        assert_eq!(window_corner_radius(true, false, true), 12.0);
        assert_eq!(window_corner_radius(true, false, false), 10.0);
        assert_eq!(window_corner_radius(false, false, true), 0.0);
        assert_eq!(window_corner_radius(true, true, true), 0.0);
        assert_eq!(window_corner_radius(true, true, false), 0.0);
    }

    #[test]
    fn default_layout_has_three_buttons() {
        let l = ButtonLayout::default_for_platform();
        assert_eq!(l.count(), 3);
        let all: Vec<_> = l.left.iter().chain(l.right.iter()).copied().collect();
        assert!(all.contains(&WindowButton::Close));
        assert!(all.contains(&WindowButton::Minimize));
        assert!(all.contains(&WindowButton::Maximize));
        // macOS keeps the traffic lights on the left; other platforms follow the
        // Windows/Linux convention of putting window controls on the right.
        #[cfg(target_os = "macos")]
        {
            assert!(l.right.is_empty());
            assert_eq!(l.left[0], WindowButton::Close);
        }
        #[cfg(not(target_os = "macos"))]
        {
            assert!(l.left.is_empty());
            assert!(l.right.contains(&WindowButton::Close));
        }
    }
}
