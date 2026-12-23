//! Themes as shadcn/ui makes them: a base color (`neutral`, `stone`, `zinc`,
//! `gray`, `slate`, …), optionally an accent theme over it (`blue`, `rose`,
//! …, the "Theme" of shadcn's theme picker) and a `--radius`; or a theme an
//! app brings, as shadcn's theme editor or tweakcn exports it, in CSS or
//! JSON.
//!
//! NSH's theme is shadcn's tokens (`nsh_base::Theme`, read from shadcn's
//! `cssVars` JSON), and an app may replace it while it runs
//! (`set_tokens`): every class naming a token (`bg-primary`,
//! `border-border`) and every binding reading `nsh_base::theme()` follows,
//! in both appearances. So a theme here is a theme file built from shadcn's
//! own values ([`ThemeConfig::to_json`]) and applied as one.
//!
//! ```ignore
//! use nsh_shadcn::theme::{self, BaseColor, Radius, ThemeColor, ThemeConfig};
//!
//! ThemeConfig::new(BaseColor::Zinc).color(ThemeColor::Blue).radius(Radius::Large).apply();
//! theme::apply_css(include_str!("theme.css"))?; // `:root { --primary: … } .dark { … }`
//! ```
//!
//! The radius: a theme here adds shadcn's derived radii as tokens
//! (`radius-sm`, `radius-md`, `radius-lg`, `radius-xl`, shadcn's
//! `@theme inline`), and since NSH 0.10 a `radius-<step>` token is what
//! `rounded-<step>` draws with, as Tailwind 4's `--radius-md` is what
//! `rounded-md` sets: with a theme from here applied, the components'
//! corners follow `--radius`. NSH's own default theme has only `radius`, so
//! an app that applies none draws Tailwind's steps (`rounded-md` is 6
//! points, shadcn's 8 px). A derived radius below zero (`--radius: 0`) is
//! drawn as none, as a browser does with the invalid length.

mod data;

use data::Vars;
use nsh_base::{Theme, ThemeError};

/// shadcn's base colors: the neutral palette every token is drawn from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum BaseColor {
    /// `neutral`, shadcn's default and NSH's.
    #[default]
    Neutral,
    /// `stone`.
    Stone,
    /// `zinc`.
    Zinc,
    /// `gray`.
    Gray,
    /// `slate`.
    Slate,
    /// `mauve`.
    Mauve,
    /// `olive`.
    Olive,
    /// `mist`.
    Mist,
    /// `taupe`.
    Taupe,
}

impl BaseColor {
    /// Every base color, in the order shadcn lists them.
    pub const ALL: [BaseColor; 9] = [
        BaseColor::Neutral,
        BaseColor::Stone,
        BaseColor::Zinc,
        BaseColor::Gray,
        BaseColor::Slate,
        BaseColor::Mauve,
        BaseColor::Olive,
        BaseColor::Mist,
        BaseColor::Taupe,
    ];

    /// Its name, as shadcn writes it (`"neutral"`).
    pub fn name(self) -> &'static str {
        match self {
            BaseColor::Neutral => "neutral",
            BaseColor::Stone => "stone",
            BaseColor::Zinc => "zinc",
            BaseColor::Gray => "gray",
            BaseColor::Slate => "slate",
            BaseColor::Mauve => "mauve",
            BaseColor::Olive => "olive",
            BaseColor::Mist => "mist",
            BaseColor::Taupe => "taupe",
        }
    }

    /// Its title, as shadcn's picker shows it (`"Neutral"`).
    pub fn title(self) -> &'static str {
        match self {
            BaseColor::Neutral => "Neutral",
            BaseColor::Stone => "Stone",
            BaseColor::Zinc => "Zinc",
            BaseColor::Gray => "Gray",
            BaseColor::Slate => "Slate",
            BaseColor::Mauve => "Mauve",
            BaseColor::Olive => "Olive",
            BaseColor::Mist => "Mist",
            BaseColor::Taupe => "Taupe",
        }
    }

    /// The base color named `name` (`"zinc"`).
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.name() == name)
    }

    fn vars(self) -> &'static Vars {
        match self {
            BaseColor::Neutral => &data::NEUTRAL,
            BaseColor::Stone => &data::STONE,
            BaseColor::Zinc => &data::ZINC,
            BaseColor::Gray => &data::GRAY,
            BaseColor::Slate => &data::SLATE,
            BaseColor::Mauve => &data::MAUVE,
            BaseColor::Olive => &data::OLIVE,
            BaseColor::Mist => &data::MIST,
            BaseColor::Taupe => &data::TAUPE,
        }
    }
}

/// shadcn's accent themes, laid over a base color: they set `primary`,
/// `secondary`, the charts' colors and the sidebar's primary.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ThemeColor {
    /// `amber`.
    Amber,
    /// `blue`.
    Blue,
    /// `cyan`.
    Cyan,
    /// `emerald`.
    Emerald,
    /// `fuchsia`.
    Fuchsia,
    /// `green`.
    Green,
    /// `indigo`.
    Indigo,
    /// `lime`.
    Lime,
    /// `orange`.
    Orange,
    /// `pink`.
    Pink,
    /// `purple`.
    Purple,
    /// `red`.
    Red,
    /// `rose`.
    Rose,
    /// `sky`.
    Sky,
    /// `teal`.
    Teal,
    /// `violet`.
    Violet,
    /// `yellow`.
    Yellow,
}

impl ThemeColor {
    /// Every accent theme, in the order shadcn lists them.
    pub const ALL: [ThemeColor; 17] = [
        ThemeColor::Amber,
        ThemeColor::Blue,
        ThemeColor::Cyan,
        ThemeColor::Emerald,
        ThemeColor::Fuchsia,
        ThemeColor::Green,
        ThemeColor::Indigo,
        ThemeColor::Lime,
        ThemeColor::Orange,
        ThemeColor::Pink,
        ThemeColor::Purple,
        ThemeColor::Red,
        ThemeColor::Rose,
        ThemeColor::Sky,
        ThemeColor::Teal,
        ThemeColor::Violet,
        ThemeColor::Yellow,
    ];

    /// Its name, as shadcn writes it (`"blue"`).
    pub fn name(self) -> &'static str {
        match self {
            ThemeColor::Amber => "amber",
            ThemeColor::Blue => "blue",
            ThemeColor::Cyan => "cyan",
            ThemeColor::Emerald => "emerald",
            ThemeColor::Fuchsia => "fuchsia",
            ThemeColor::Green => "green",
            ThemeColor::Indigo => "indigo",
            ThemeColor::Lime => "lime",
            ThemeColor::Orange => "orange",
            ThemeColor::Pink => "pink",
            ThemeColor::Purple => "purple",
            ThemeColor::Red => "red",
            ThemeColor::Rose => "rose",
            ThemeColor::Sky => "sky",
            ThemeColor::Teal => "teal",
            ThemeColor::Violet => "violet",
            ThemeColor::Yellow => "yellow",
        }
    }

    /// Its title, as shadcn's picker shows it (`"Blue"`).
    pub fn title(self) -> &'static str {
        match self {
            ThemeColor::Amber => "Amber",
            ThemeColor::Blue => "Blue",
            ThemeColor::Cyan => "Cyan",
            ThemeColor::Emerald => "Emerald",
            ThemeColor::Fuchsia => "Fuchsia",
            ThemeColor::Green => "Green",
            ThemeColor::Indigo => "Indigo",
            ThemeColor::Lime => "Lime",
            ThemeColor::Orange => "Orange",
            ThemeColor::Pink => "Pink",
            ThemeColor::Purple => "Purple",
            ThemeColor::Red => "Red",
            ThemeColor::Rose => "Rose",
            ThemeColor::Sky => "Sky",
            ThemeColor::Teal => "Teal",
            ThemeColor::Violet => "Violet",
            ThemeColor::Yellow => "Yellow",
        }
    }

    /// The accent theme named `name` (`"blue"`).
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.name() == name)
    }

    fn vars(self) -> &'static Vars {
        match self {
            ThemeColor::Amber => &data::AMBER,
            ThemeColor::Blue => &data::BLUE,
            ThemeColor::Cyan => &data::CYAN,
            ThemeColor::Emerald => &data::EMERALD,
            ThemeColor::Fuchsia => &data::FUCHSIA,
            ThemeColor::Green => &data::GREEN,
            ThemeColor::Indigo => &data::INDIGO,
            ThemeColor::Lime => &data::LIME,
            ThemeColor::Orange => &data::ORANGE,
            ThemeColor::Pink => &data::PINK,
            ThemeColor::Purple => &data::PURPLE,
            ThemeColor::Red => &data::RED,
            ThemeColor::Rose => &data::ROSE,
            ThemeColor::Sky => &data::SKY,
            ThemeColor::Teal => &data::TEAL,
            ThemeColor::Violet => &data::VIOLET,
            ThemeColor::Yellow => &data::YELLOW,
        }
    }
}

/// shadcn's radii (`RADII` of its theme picker), the value of `--radius`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Radius {
    /// `0`.
    None,
    /// `0.45rem`.
    Small,
    /// `0.625rem`, shadcn's default.
    #[default]
    Medium,
    /// `0.875rem`.
    Large,
}

impl Radius {
    /// Every radius, smallest first.
    pub const ALL: [Radius; 4] = [Radius::None, Radius::Small, Radius::Medium, Radius::Large];

    /// Its name, as shadcn writes it (`"medium"`).
    pub fn name(self) -> &'static str {
        match self {
            Radius::None => "none",
            Radius::Small => "small",
            Radius::Medium => "medium",
            Radius::Large => "large",
        }
    }

    /// Its title, as shadcn's picker shows it (`"Medium"`).
    pub fn title(self) -> &'static str {
        match self {
            Radius::None => "None",
            Radius::Small => "Small",
            Radius::Medium => "Medium",
            Radius::Large => "Large",
        }
    }

    /// The radius named `name` (`"large"`).
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|r| r.name() == name)
    }

    /// Its value in `rem` (16 points).
    pub fn rem(self) -> f32 {
        match self {
            Radius::None => 0.0,
            Radius::Small => 0.45,
            Radius::Medium => 0.625,
            Radius::Large => 0.875,
        }
    }
}

/// shadcn's color tokens: every base color sets them all, in both
/// appearances.
const COLOR_TOKENS: [&str; 31] = [
    "background",
    "foreground",
    "card",
    "card-foreground",
    "popover",
    "popover-foreground",
    "primary",
    "primary-foreground",
    "secondary",
    "secondary-foreground",
    "muted",
    "muted-foreground",
    "accent",
    "accent-foreground",
    "destructive",
    "border",
    "input",
    "ring",
    "chart-1",
    "chart-2",
    "chart-3",
    "chart-4",
    "chart-5",
    "sidebar",
    "sidebar-foreground",
    "sidebar-primary",
    "sidebar-primary-foreground",
    "sidebar-accent",
    "sidebar-accent-foreground",
    "sidebar-border",
    "sidebar-ring",
];

/// shadcn's radii derived from `--radius` (its `@theme inline`), which a
/// theme here adds as tokens.
const DERIVED_RADII: [(&str, &str); 4] = [
    ("radius-sm", "max(0px, calc(var(--radius) - 4px))"),
    ("radius-md", "max(0px, calc(var(--radius) - 2px))"),
    ("radius-lg", "var(--radius)"),
    ("radius-xl", "calc(var(--radius) + 4px)"),
];

/// A theme as shadcn's picker makes one: a base color, an accent theme over
/// it or none, and a radius. The default is shadcn's (and NSH's): neutral,
/// no accent, `0.625rem`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThemeConfig {
    /// The base color.
    pub base_color: BaseColor,
    /// The accent theme over it, if any.
    pub color: Option<ThemeColor>,
    /// `--radius`, in `rem`.
    pub radius_rem: f32,
}

impl Default for ThemeConfig {
    fn default() -> Self {
        ThemeConfig::new(BaseColor::default())
    }
}

impl ThemeConfig {
    /// The theme of `base_color`, with no accent and shadcn's radius.
    pub fn new(base_color: BaseColor) -> Self {
        ThemeConfig {
            base_color,
            color: None,
            radius_rem: Radius::Medium.rem(),
        }
    }

    /// With accent theme `color` over the base color.
    pub fn color(mut self, color: ThemeColor) -> Self {
        self.color = Some(color);
        self
    }

    /// With `--radius` `radius`.
    pub fn radius(mut self, radius: Radius) -> Self {
        self.radius_rem = radius.rem();
        self
    }

    /// With `--radius` `rem` rem (`0.3` for `0.3rem`).
    pub fn radius_rem(mut self, rem: f32) -> Self {
        self.radius_rem = rem.max(0.0);
        self
    }

    /// Its CSS variables, without `--`: `(theme, light, dark)`, each
    /// accent value over the base color's (shadcn's `buildTheme`).
    fn vars(&self) -> [Vec<(&'static str, String)>; 3] {
        let mut theme = vec![("radius", format!("{}rem", self.radius_rem))];
        theme.extend(DERIVED_RADII.iter().map(|(k, v)| (*k, v.to_string())));
        let merge = |base: &'static [(&'static str, &'static str)],
                     over: Option<&'static [(&'static str, &'static str)]>| {
            let mut out: Vec<(&'static str, String)> = base
                .iter()
                .filter(|(k, _)| *k != "radius")
                .map(|(k, v)| (*k, v.to_string()))
                .collect();
            for (k, v) in over.unwrap_or(&[]) {
                match out.iter_mut().find(|(name, _)| name == k) {
                    Some(entry) => entry.1 = v.to_string(),
                    None => out.push((k, v.to_string())),
                }
            }
            out
        };
        let base = self.base_color.vars();
        let over = self.color.map(ThemeColor::vars);
        [
            theme,
            merge(base.light, over.map(|v| v.light)),
            merge(base.dark, over.map(|v| v.dark)),
        ]
    }

    /// The theme as a theme file, shadcn's registry item `cssVars` (what
    /// `nsh.json`'s `"theme"` and TSX's `setTheme` take).
    pub fn to_json(&self) -> String {
        let [theme, light, dark] = self.vars();
        css_vars_json(&theme, &light, &dark)
    }

    /// The theme, as NSH reads it.
    pub fn to_theme(&self) -> Theme {
        Theme::from_json(&self.to_json()).expect("a theme file of shadcn's values")
    }

    /// Draws the app with this theme from now on, in both appearances.
    pub fn apply(&self) {
        apply(self.to_theme());
    }
}

/// Draws the app with `theme` from now on: every class naming a token and
/// every binding reading `nsh_base::theme()` follows, in both appearances.
/// It replaces the app's own theme (`nsh.json`'s `"theme"`) while the app
/// runs.
pub fn apply(theme: Theme) {
    nsh_core::prelude::set_tokens(theme);
}

/// Applies the theme of [`from_css`].
pub fn apply_css(css: &str) -> Result<(), ThemeError> {
    apply(from_css(css)?);
    Ok(())
}

/// Applies the theme of [`from_json`].
pub fn apply_json(json: &str) -> Result<(), ThemeError> {
    apply(from_json(json)?);
    Ok(())
}

/// The theme of theme file `json`, shadcn's `cssVars` (a registry item, as
/// shadcn's themes and tweakcn export it), over shadcn's neutral one. A
/// value of shadcn's color tokens that NSH cannot read as a color is an
/// error that names it, as are the values NSH itself reports; other
/// variables NSH draws nothing with (shadows, `--spacing`) are left out.
/// shadcn's themes before Tailwind 4 write colors as HSL channels
/// (`222.2 47.4% 11.2%`, for `hsl(var(--primary))`): they are read as
/// `hsl(…)`.
pub fn from_json(json: &str) -> Result<Theme, ThemeError> {
    let json = checked(json)?;
    let (theme, ignored) = Theme::from_json_lenient(&json)?;
    if ignored.is_empty() {
        Ok(theme)
    } else {
        Err(ThemeError(ignored.join("; ")))
    }
}

/// `json` with HSL channels written as `hsl(…)`, or an error naming a
/// color token whose value is no color: NSH leaves such a value out
/// without a word, and the token keeps the default's.
fn checked(json: &str) -> Result<String, ThemeError> {
    use nsh_core::JsonValue;
    let mut value: JsonValue = json
        .parse()
        .map_err(|e| ThemeError(format!("not JSON: {e}")))?;
    let Some(vars) = value.get_mut("cssVars").and_then(JsonValue::as_object_mut) else {
        // NSH reports it.
        return Ok(json.to_owned());
    };
    let mut errors = Vec::new();
    for (section, fields) in vars.iter_mut() {
        let Some(fields) = fields.as_object_mut() else {
            continue;
        };
        for (name, field) in fields.iter_mut() {
            let Some(text) = field.as_str() else { continue };
            let text = text.trim();
            if is_hsl_channels(text) {
                *field = JsonValue::String(format!("hsl({text})"));
                continue;
            }
            let derived = text.contains("var(") || text.starts_with("color-mix(");
            if COLOR_TOKENS.contains(&name.as_str())
                && !derived
                && nsh_core::Color::parse(text).is_none()
            {
                errors.push(format!("cssVars.{section}.{name}: {text} is no color"));
            }
        }
    }
    if errors.is_empty() {
        Ok(value.to_string())
    } else {
        Err(ThemeError(errors.join("; ")))
    }
}

/// Whether `value` is HSL channels: `222.2 47.4% 11.2%`.
fn is_hsl_channels(value: &str) -> bool {
    let number = |s: &str| !s.is_empty() && s.parse::<f32>().is_ok();
    let parts: Vec<&str> = value.split_whitespace().collect();
    match parts.as_slice() {
        [h, s, l] => {
            number(h)
                && s.strip_suffix('%').is_some_and(number)
                && l.strip_suffix('%').is_some_and(number)
        }
        _ => false,
    }
}

/// The theme of `css`, a theme as shadcn's theme editor ("Copy code") or
/// tweakcn exports it: `:root { --background: oklch(1 0 0); … }` and
/// `.dark { … }`, over shadcn's neutral one. A value NSH cannot read is an
/// error that names it; see [`css_to_json`].
pub fn from_css(css: &str) -> Result<Theme, ThemeError> {
    from_json(&css_to_json(css)?)
}

/// Theme CSS (see [`from_css`]) as the theme file NSH reads, shadcn's
/// `cssVars`: `:root`'s variables are `light`'s, `.dark`'s are `dark`'s,
/// and of `@theme inline` only the radii it derives (`--radius-md:
/// calc(var(--radius) - 2px)`) are kept, in `theme`: its `--color-*:
/// var(--*)` are what NSH's classes do by themselves. Comments and other
/// rules (`@layer base`, `@import`) are left out.
pub fn css_to_json(css: &str) -> Result<String, ThemeError> {
    let css = strip_comments(css);
    let (mut theme, mut light, mut dark) = (Vec::new(), Vec::new(), Vec::new());
    let mut found = false;
    let mut rest = css.as_str();
    while let Some(open) = rest.find('{') {
        let selector = rest[..open].trim();
        // The rule's last part (`@layer base` before `{` of `:root`).
        let selector = selector.rsplit([';', '}']).next().unwrap_or("").trim();
        let body_start = open + 1;
        let Some(close) = matching_brace(rest, open) else {
            return Err(ThemeError(format!("`{selector}`: no closing brace")));
        };
        let body = &rest[body_start..close];
        let target = match selector {
            ":root" | "html" | ":root, :host" => Some(&mut light),
            ".dark" | ":root.dark" | "html.dark" | ".dark, .dark *" => Some(&mut dark),
            s if s.starts_with("@theme") => Some(&mut theme),
            s if s.starts_with("@layer") || s.starts_with("@media") => {
                // A block of rules: look inside it.
                rest = &rest[body_start..];
                continue;
            }
            _ => None,
        };
        if let Some(target) = target {
            let in_theme = selector.starts_with("@theme");
            for decl in body.split(';') {
                let Some((name, value)) = decl.split_once(':') else {
                    continue;
                };
                let (name, value) = (name.trim(), value.trim());
                let Some(name) = name.strip_prefix("--") else {
                    continue;
                };
                if in_theme && !name.starts_with("radius-") {
                    continue;
                }
                found = true;
                // A radius below zero is invalid CSS, so a browser draws
                // none; NSH 0.10 drops the class instead (`--radius: 0`
                // makes `calc(var(--radius) - 4px)` negative).
                let value = if in_theme {
                    format!("max(0px, {value})")
                } else {
                    value.to_string()
                };
                target.push((name, value));
            }
        }
        rest = &rest[close + 1..];
    }
    if !found {
        return Err(ThemeError(
            "no `:root { --name: value; }` or `.dark { … }` variables".into(),
        ));
    }
    Ok(css_vars_json(&theme, &light, &dark))
}

/// Where the brace opened at `open` closes.
fn matching_brace(s: &str, open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (i, c) in s[open..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(open + i);
                }
            }
            _ => {}
        }
    }
    None
}

/// `css` without its `/* … */` comments.
fn strip_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        rest = match rest[start + 2..].find("*/") {
            Some(end) => &rest[start + 2 + end + 2..],
            None => "",
        };
    }
    out.push_str(rest);
    out
}

/// `{ "cssVars": { "theme": …, "light": …, "dark": … } }`.
fn css_vars_json<K: AsRef<str>>(
    theme: &[(K, String)],
    light: &[(K, String)],
    dark: &[(K, String)],
) -> String {
    let object = |vars: &[(K, String)]| {
        let fields: Vec<String> = vars
            .iter()
            .map(|(k, v)| format!("{}: {}", json_string(k.as_ref()), json_string(v)))
            .collect();
        format!("{{ {} }}", fields.join(", "))
    };
    format!(
        "{{ \"cssVars\": {{ \"theme\": {}, \"light\": {}, \"dark\": {} }} }}",
        object(theme),
        object(light),
        object(dark)
    )
}

/// `s` as a JSON string.
fn json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests;
