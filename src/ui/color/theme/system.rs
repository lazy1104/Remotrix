use super::*;

/// Best-effort detection of the OS-level dark-mode preference. Maps
/// mundy's `ColorScheme`: Dark → true, Light → false, NoPreference → false
/// (light fallback matches the prior `dark-light::Mode::Unspecified`
/// behavior on platforms without a confident signal). The 2 s timeout
/// bounds the DBus / portal round-trip on Linux.
pub fn detect_dark() -> bool {
    let pref = mundy::Preferences::once_blocking(
        mundy::Interest::ColorScheme,
        std::time::Duration::from_secs(2),
    );
    matches!(
        pref.map(|p| p.color_scheme)
            .unwrap_or(mundy::ColorScheme::Light),
        mundy::ColorScheme::Dark
    )
}

/// Live stream of OS dark-mode transitions. mundy's stream emits an
/// initial snapshot and then a transition on every change (duplicate
/// preferences are filtered by the wrapper). `ColorScheme::NoPreference`
/// is mapped to `false` to match the [`detect_dark`] fallback.
pub fn system_dark_stream() -> impl iced::futures::Stream<Item = bool> + Send + 'static {
    mundy::Preferences::stream(mundy::Interest::ColorScheme).filter_map(|p| {
        let dark = matches!(p.color_scheme, mundy::ColorScheme::Dark);
        iced::futures::future::ready(Some(dark))
    })
}

/// True iff the OS currently reports an accent color the app can use.
/// Cached for the lifetime of the process because the platform-side
/// capability (macOS 14+ / Windows 11 / GNOME with GSettings) does not
/// change while the app runs. Computed lazily on first call.
pub fn system_accent_supported() -> bool {
    static SUPPORTED: OnceLock<bool> = OnceLock::new();
    *SUPPORTED.get_or_init(|| {
        mundy::Preferences::once_blocking(
            mundy::Interest::AccentColor,
            std::time::Duration::from_secs(2),
        )
        .and_then(|p| p.accent_color.0)
        .is_some()
    })
}

/// One-shot read of the OS accent color in sRGB. Returns `None` when the
/// platform exposes none (most Linux DEs, macOS < 14, Win10). Alpha is
/// dropped — OS accents are opaque in practice.
pub fn detect_system_accent() -> Option<Color> {
    let srgba = mundy::Preferences::once_blocking(
        mundy::Interest::AccentColor,
        std::time::Duration::from_secs(2),
    )
    .and_then(|p| p.accent_color.0)?;
    Some(Color::from_rgb(
        srgba.red as f32,
        srgba.green as f32,
        srgba.blue as f32,
    ))
}

/// Live OS-accent stream. Each emitted item is a real transition (mundy
/// filters duplicate `AccentColor` values). Items with alpha < 1.0 are
/// normalized to opaque so `Theme::custom` always gets a solid color.
pub fn system_accent_stream() -> impl iced::futures::Stream<Item = Color> + Send + 'static {
    mundy::Preferences::stream(mundy::Interest::AccentColor).filter_map(|p| {
        let a = p.accent_color.0;
        let srgba = match a {
            Some(c) => c,
            None => return iced::futures::future::ready(None),
        };
        iced::futures::future::ready(Some(Color::from_rgb(
            srgba.red as f32,
            srgba.green as f32,
            srgba.blue as f32,
        )))
    })
}

/// Resolve a [`ThemeMode`] to a concrete `is_dark` boolean. When `mode`
/// is [`ThemeMode::System`], `system_dark` is consulted first so the
/// caller can pin the value for tests.
pub fn resolve_mode(mode: ThemeMode, system_dark: Option<bool>) -> bool {
    match mode {
        ThemeMode::Dark => true,
        ThemeMode::Light => false,
        ThemeMode::System => system_dark.unwrap_or_else(detect_dark),
    }
}

/// Name of the bundled CJK fallback font (HarmonyOS Sans SC).
pub const BUNDLED_FONT_NAME: &str = "HarmonyOS Sans SC";

static FONT_CACHE: LazyLock<Mutex<HashMap<String, Font>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Resolve a font family string into an [`iced::Font`], with a process-wide
/// cache so the `&'static str` lifetime requirement doesn't leak every
/// distinct call site.
pub fn font_from_family(family: &str) -> Font {
    let trimmed = family.trim();
    if trimmed.is_empty() {
        return Font::DEFAULT;
    }
    if let Some(font) = FONT_CACHE.lock().ok().and_then(|c| c.get(trimmed).copied()) {
        return font;
    }
    let leaked: &'static str = Box::leak(trimmed.to_string().into_boxed_str());
    let font = Font::with_name(leaked);
    if let Ok(mut cache) = FONT_CACHE.lock() {
        cache.insert(trimmed.to_string(), font);
    }
    font
}

static FONT_FAMILIES: std::sync::Mutex<Option<(crate::i18n::Locale, &'static [FontFamily])>> =
    std::sync::Mutex::new(None);
static FONT_RAW: OnceLock<Vec<Vec<(String, fontdb::Language)>>> = OnceLock::new();

/// One font family surfaced by [`system_font_families`]: `id` is the
/// English (or otherwise first) name recorded in the font's `name`
/// table and is what `iced::Font::with_name` plus
/// `Settings.font_family` expect; `display` is the localised name
/// resolved against the active UI locale, or `id` when no match is
/// found.
#[derive(Debug, Clone)]
pub struct FontFamily {
    pub id: String,
    pub display: String,
}

fn pick_display_name(
    families: &[(String, fontdb::Language)],
    locale: crate::i18n::Locale,
) -> (String, String) {
    let id = match families.first() {
        Some((name, _)) => name.clone(),
        None => return (String::new(), String::new()),
    };
    if locale != crate::i18n::Locale::ZhCN {
        return (id.clone(), id);
    }
    let display = families
        .iter()
        .skip(1)
        .find_map(|(name, lang)| {
            if lang.primary_language() == "Chinese" {
                Some(name.clone())
            } else {
                None
            }
        })
        .unwrap_or_else(|| id.clone());
    (id, display)
}

fn raw_font_families() -> &'static [Vec<(String, fontdb::Language)>] {
    FONT_RAW
        .get_or_init(|| {
            let mut db = fontdb::Database::new();
            db.load_system_fonts();
            let mut raw: Vec<Vec<(String, fontdb::Language)>> =
                db.faces().map(|f| f.families.clone()).collect();
            raw.sort_by(|a, b| {
                let ka = a.first().map(|(n, _)| n.to_lowercase()).unwrap_or_default();
                let kb = b.first().map(|(n, _)| n.to_lowercase()).unwrap_or_default();
                ka.cmp(&kb)
            });
            raw.dedup_by(|a, b| {
                a.first().map(|(n, _)| n.to_lowercase()) == b.first().map(|(n, _)| n.to_lowercase())
            });
            raw
        })
        .as_slice()
}

/// Sorted, de-duplicated list of font families available on the system,
/// used by the settings dialog font picker. Each entry exposes both
/// the English `id` (for `Font::with_name` and persistence) and a
/// locale-aware `display` name. The cache rebuilds when the active
/// locale changes; each rebuild `Box::leak`s a fresh slice (rare,
/// only at startup and on locale switch).
pub fn system_font_families() -> &'static [FontFamily] {
    let locale = crate::i18n::current_locale();
    let mut cache = FONT_FAMILIES.lock().unwrap_or_else(|e| e.into_inner());
    let needs_rebuild = cache
        .as_ref()
        .map(|(cached_locale, _)| *cached_locale != locale)
        .unwrap_or(true);
    if needs_rebuild {
        let families: Vec<FontFamily> = raw_font_families()
            .iter()
            .map(|f| {
                let (id, display) = pick_display_name(f, locale);
                FontFamily { id, display }
            })
            .filter(|f| !f.id.is_empty())
            .collect();
        let leaked: &'static [FontFamily] = Box::leak(families.into_boxed_slice());
        *cache = Some((locale, leaked));
    }
    cache.as_ref().map(|(_, v)| *v).unwrap_or(&[])
}
