//! Colours from the desktop: Infynitae's theme when it runs (`LOOK_*` from
//! `infynitae-edge-apps --print-theme`), Windows' light/dark mode and accent colour on Windows,
//! another Linux desktop's through the desktop portal, else egui's dark look.

use eframe::egui::{self, Color32, CornerRadius, FontId, RichText, Stroke};
use std::path::PathBuf;
use std::sync::RwLock;
use std::time::{Duration, Instant, SystemTime};

#[derive(Clone, Copy, PartialEq)]
pub struct Colors {
    pub card: Color32,
    pub edge: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub corners: f32,
}

struct ThemeCache {
    colors: Option<Colors>,
    look_mtime: Option<SystemTime>,
    last_check: Option<Instant>,
}

static CACHE: RwLock<ThemeCache> = RwLock::new(ThemeCache {
    colors: None,
    look_mtime: None,
    last_check: None,
});

pub fn hex(s: &str) -> Option<Color32> {
    let s = s.trim().trim_matches('"').trim_matches('\'').strip_prefix('#')?;
    let v = u32::from_str_radix(s.get(..6)?, 16).ok()?;
    Some(Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8))
}

fn look_path() -> Option<PathBuf> {
    if cfg!(windows) {
        return None;
    }
    let base = std::env::var_os("XDG_CACHE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?;
    Some(base.join("infynitae").join("look"))
}

fn look_mtime() -> Option<SystemTime> {
    std::fs::metadata(look_path()?).ok()?.modified().ok()
}

fn parse_look_text(text: &str) -> Option<Colors> {
    let raw = |k: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(&format!("LOOK_{k}=")))
            .map(|v| v.trim().trim_matches('"').trim_matches('\''))
    };
    let get = |k: &str| raw(k).and_then(hex);
    let (card, text_c, accent) = (get("CARD")?, get("TEXT")?, get("ACCENT")?);
    let corners = raw("CORNERS")
        .and_then(|v| v.parse::<f32>().ok())
        .map(|c| c.clamp(0.0, 24.0))
        .unwrap_or(6.0);
    Some(Colors {
        card,
        edge: get("EDGE").unwrap_or(card.lerp_to_gamma(text_c, 0.2)),
        text: text_c,
        muted: get("MUTED").unwrap_or(card.lerp_to_gamma(text_c, 0.6)),
        accent,
        corners,
    })
}

fn infynitae() -> Option<Colors> {
    if cfg!(windows) {
        return None;
    }
    if let Some(path) = look_path() {
        if let Ok(text) = std::fs::read_to_string(path) {
            if let Some(c) = parse_look_text(&text) {
                return Some(c);
            }
        }
    }
    let out = std::process::Command::new("infynitae-edge-apps")
        .arg("--print-theme")
        .output()
        .ok()?;
    parse_look_text(&String::from_utf8_lossy(&out.stdout))
}

/// A DWORD under HKEY_CURRENT_USER.
#[cfg(windows)]
fn reg_dword(key: &str, value: &str) -> Option<u32> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    let w = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (key, value) = (w(key), w(value));
    let mut data = 0u32;
    let mut size = 4u32;
    // SAFETY: NUL-terminated wide strings and a 4-byte buffer for a DWORD
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&mut data as *mut u32).cast(),
            &mut size,
        )
    };
    (r == 0).then_some(data)
}

/// egui's light or dark look as Alyae's colours, with the desktop's accent.
fn plain(v: &egui::Visuals, accent: Color32) -> Colors {
    Colors {
        card: v.panel_fill,
        edge: v.widgets.noninteractive.bg_stroke.color,
        text: v.text_color(),
        muted: v.weak_text_color(),
        accent,
        corners: 6.0,
    }
}

/// Windows' app mode (light or dark) and accent colour.
#[cfg(windows)]
fn windows() -> Option<Colors> {
    let light = reg_dword(
        r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
        "AppsUseLightTheme",
    )
    .is_some_and(|v| v != 0);
    let v = if light {
        egui::Visuals::light()
    } else {
        egui::Visuals::dark()
    };
    // AccentColor is 0xAABBGGRR
    let accent = reg_dword(r"Software\Microsoft\Windows\DWM", "AccentColor")
        .map(|c| Color32::from_rgb(c as u8, (c >> 8) as u8, (c >> 16) as u8))
        .unwrap_or(v.selection.bg_fill);
    Some(plain(&v, accent))
}

#[cfg(not(windows))]
fn windows() -> Option<Colors> {
    None
}

/// One `org.freedesktop.appearance` value from the desktop portal, as busctl prints it
/// (`v u 1`, `v (ddd) 0.8 0.44 0.66`): the words after the type.
#[cfg(not(windows))]
fn portal_value(key: &str) -> Option<Vec<String>> {
    let out = std::process::Command::new("busctl")
        .args([
            "--user",
            "--timeout=1",
            "call",
            "org.freedesktop.portal.Desktop",
            "/org/freedesktop/portal/desktop",
            "org.freedesktop.portal.Settings",
            "ReadOne",
            "ss",
            "org.freedesktop.appearance",
            key,
        ])
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    let text = String::from_utf8_lossy(&out.stdout);
    Some(text.split_whitespace().skip(2).map(str::to_owned).collect())
}

/// Any other Linux desktop (GNOME, KDE, ...): its light or dark preference and accent colour
/// through the desktop portal, as Windows' come from the registry.
#[cfg(not(windows))]
fn portal() -> Option<Colors> {
    let scheme = portal_value("color-scheme")?;
    let accent = portal_value("accent-color");
    match portal_from(&scheme, accent.as_deref()) {
        (Some(_), colors) => Some(colors),
        (None, _) => None,
    }
}

/// The colours from the portal's words: `color-scheme` 1 is dark, 2 light, 0 no preference
/// (`None`, egui's dark look is used then); `accent-color` three 0-1 floats, out of range = none.
#[cfg(not(windows))]
fn portal_from(scheme: &[String], accent: Option<&[String]>) -> (Option<bool>, Colors) {
    let light = match scheme.first().map(String::as_str) {
        Some("2") => Some(true),
        Some("1") => Some(false),
        _ => None,
    };
    let v = if light == Some(true) {
        egui::Visuals::light()
    } else {
        egui::Visuals::dark()
    };
    let accent = accent
        .map(|w| {
            w.iter()
                .map(|x| x.parse::<f64>().ok().filter(|f| (0.0..=1.0).contains(f)))
                .collect::<Option<Vec<_>>>()
        })
        .and_then(|c| c.filter(|c| c.len() == 3))
        .map(|c| {
            Color32::from_rgb(
                (c[0] * 255.0).round() as u8,
                (c[1] * 255.0).round() as u8,
                (c[2] * 255.0).round() as u8,
            )
        })
        .unwrap_or(v.selection.bg_fill);
    (light, plain(&v, accent))
}

#[cfg(windows)]
fn portal() -> Option<Colors> {
    None
}

fn load_colors() -> Colors {
    infynitae()
        .or_else(windows)
        .or_else(portal)
        .unwrap_or_else(|| {
            let v = egui::Visuals::dark();
            plain(&v, v.selection.bg_fill)
        })
}

/// The desktop's colours, or egui's own dark look's where the desktop gives none.
pub fn colors() -> Colors {
    if let Ok(guard) = CACHE.read() {
        if let Some(c) = guard.colors {
            return c;
        }
    }
    let c = load_colors();
    let mtime = look_mtime();
    if let Ok(mut guard) = CACHE.write() {
        guard.colors = Some(c);
        guard.look_mtime = mtime;
        guard.last_check = Some(Instant::now());
    }
    c
}

/// Re-applies the desktop theme if `~/.cache/infynitae/look` changed (checked at most every 2 s).
pub fn maybe_reload(ctx: &egui::Context) {
    let should_check = CACHE
        .read()
        .ok()
        .map(|g| g.last_check.is_none_or(|t| t.elapsed() >= Duration::from_secs(2)))
        .unwrap_or(false);
    if !should_check {
        return;
    }
    let mtime = look_mtime();
    let changed = if let Ok(mut guard) = CACHE.write() {
        guard.last_check = Some(Instant::now());
        if guard.look_mtime != mtime {
            guard.look_mtime = mtime;
            let next = load_colors();
            let diff = guard.colors != Some(next);
            guard.colors = Some(next);
            diff
        } else {
            false
        }
    } else {
        false
    };
    if changed {
        apply(ctx);
    }
}

/// The one grid everything sits on: every button, box and menu is `H` tall, `GAP` apart, and the
/// panels keep `MARGIN` to their edges, so edges line up across the window.
pub const H: f32 = 28.0;
pub const GAP: f32 = 6.0;
pub const MARGIN: i8 = 8;
/// A table row, and the status line's own smaller controls.
pub const ROW: f32 = 26.0;
pub const SMALL: f32 = 20.0;

/// A panel's frame on the grid: the same margin on every side.
pub fn panel(ctx: &egui::Context) -> egui::Frame {
    egui::Frame::central_panel(&ctx.global_style()).inner_margin(egui::Margin::same(MARGIN))
}

/// The main window's controls on the grid (dialogs and menus keep egui's compact sizes).
pub fn grid(ui: &mut egui::Ui) {
    let sp = ui.spacing_mut();
    sp.item_spacing = egui::vec2(GAP, GAP);
    sp.interact_size.y = H;
    sp.button_padding = egui::vec2(10.0, 0.0);
}

pub fn apply(ctx: &egui::Context) {
    let c = colors();
    let dark = c.card.r() as u32 + c.card.g() as u32 + c.card.b() as u32 <= 384;
    let mut v = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    let lift = |k: f32| c.card.lerp_to_gamma(c.text, k);
    v.panel_fill = c.card;
    v.window_fill = c.card;
    v.window_stroke = Stroke::new(1.0, c.edge);
    v.extreme_bg_color = lift(0.04);
    v.faint_bg_color = lift(0.025);
    v.override_text_color = Some(c.text);
    v.weak_text_color = Some(c.muted);
    v.hyperlink_color = c.accent;
    // the chosen rows of the account list (and selected text): a solid band of the accent over
    // the panel, strong enough to read as the highlight, soft enough for the text on it
    v.selection.bg_fill = c.card.lerp_to_gamma(c.accent, 0.45);
    v.selection.stroke = Stroke::new(1.0, c.text);
    v.widgets.noninteractive.bg_stroke.color = c.edge;
    for (w, k) in [
        (&mut v.widgets.inactive, 0.08),
        (&mut v.widgets.hovered, 0.14),
    ] {
        w.bg_fill = lift(k);
        w.weak_bg_fill = lift(k);
    }
    let cr = CornerRadius::same(c.corners.round().clamp(0.0, 24.0) as u8);
    let sm = CornerRadius::same((c.corners * 0.6).round().clamp(0.0, 16.0) as u8);
    v.window_corner_radius = cr;
    v.menu_corner_radius = sm;
    v.widgets.noninteractive.corner_radius = sm;
    v.widgets.inactive.corner_radius = sm;
    v.widgets.hovered.corner_radius = sm;
    v.widgets.active.corner_radius = sm;
    v.widgets.open.corner_radius = sm;
    v.widgets.active.bg_fill = c.accent.gamma_multiply(0.45);
    v.widgets.active.weak_bg_fill = c.accent.gamma_multiply(0.45);
    ctx.set_visuals(v);
    // labels are not text to select: rows and cards take the click, Copy buttons copy
    ctx.global_style_mut(|style| style.interaction.selectable_labels = false);
}

/// Picks black or white text for maximum contrast against `accent`.
fn on_accent(accent: Color32) -> Color32 {
    let luma = 0.2126 * (accent.r() as f32)
        + 0.7152 * (accent.g() as f32)
        + 0.0722 * (accent.b() as f32);
    if luma >= 140.0 {
        Color32::from_rgb(0x11, 0x13, 0x17)
    } else {
        Color32::from_rgb(0xf4, 0xf6, 0xfa)
    }
}

/// The big button (Join Server), in the accent.
pub fn primary(label: &str) -> egui::Button<'static> {
    let c = colors();
    egui::Button::new(RichText::new(label.to_string()).strong().color(on_accent(c.accent)))
        .fill(c.accent)
}

/// A small label, as "GROUP:".
pub fn tag(text: &str) -> RichText {
    RichText::new(text.to_uppercase())
        .color(colors().muted)
        .font(FontId::proportional(11.0))
        .strong()
}

// the portal is Linux's: on Windows there is nothing here to test
#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;

    fn words(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn portal_scheme_and_accent_are_read() {
        let (light, c) = portal_from(&words("2"), Some(&words("0.8 0.439216 0.662745")));
        assert_eq!(light, Some(true));
        assert_eq!(c.accent, Color32::from_rgb(204, 112, 169));
        let (light, c) = portal_from(&words("1"), Some(&words("2 0 0")));
        assert_eq!(light, Some(false));
        // no usable accent from the desktop: egui's own
        assert_eq!(c.accent, egui::Visuals::dark().selection.bg_fill);
        assert_eq!(c.card, egui::Visuals::dark().panel_fill);
        assert_eq!(portal_from(&words("0"), None).0, None);
    }

    #[test]
    fn parse_look_text_reads_oled_single_quotes_and_corners() {
        let sample = "LOOK_CARD='#000000'\nLOOK_TEXT=\"#eef2f8\"\nLOOK_ACCENT='#e28dc2'\nLOOK_CORNERS=\"10\"\n";
        let c = parse_look_text(sample).unwrap();
        assert_eq!(c.card, Color32::from_rgb(0, 0, 0));
        assert_eq!(c.accent, Color32::from_rgb(0xe2, 0x8d, 0xc2));
        assert_eq!(c.corners, 10.0);
    }
}
