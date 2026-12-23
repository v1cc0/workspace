use nsh_base::Theme;
use nsh_core::{Color, color::Hsla};

use super::*;

/// The color CSS writes `value` as.
fn css(value: &str) -> Hsla {
    Hsla::from(Color::parse(value).unwrap_or_else(|| panic!("a CSS color: {value}")))
}

/// `name`'s light and dark colors in `theme`.
fn colors(theme: &Theme, name: &str) -> (Hsla, Hsla) {
    let c = theme
        .color(name)
        .unwrap_or_else(|| panic!("a color `{name}`"));
    (c.light, c.dark)
}

/// The value `vars` gives `name`.
fn value(vars: &'static [(&'static str, &'static str)], name: &str) -> &'static str {
    let found = vars.iter().find(|(k, _)| *k == name).map(|(_, v)| *v);
    found.unwrap_or_else(|| panic!("`{name}` in the table"))
}

#[test]
fn every_base_color_sets_every_token_in_both_appearances() {
    for base in BaseColor::ALL {
        let vars = base.vars();
        for name in COLOR_TOKENS {
            assert!(
                vars.light.iter().any(|(k, _)| *k == name),
                "{}: light `{name}`",
                base.name()
            );
            assert!(
                vars.dark.iter().any(|(k, _)| *k == name),
                "{}: dark `{name}`",
                base.name()
            );
        }
        let light: Vec<_> = vars
            .light
            .iter()
            .map(|(k, _)| *k)
            .filter(|k| *k != "radius")
            .collect();
        let dark: Vec<_> = vars.dark.iter().map(|(k, _)| *k).collect();
        assert_eq!(
            light.len(),
            COLOR_TOKENS.len(),
            "{}: light has only shadcn's tokens",
            base.name()
        );
        assert_eq!(
            dark.len(),
            COLOR_TOKENS.len(),
            "{}: dark has only shadcn's tokens",
            base.name()
        );
    }
}

#[test]
fn every_theme_reads_whole() {
    for base in BaseColor::ALL {
        let mut configs = vec![ThemeConfig::new(base)];
        configs.extend(ThemeColor::ALL.map(|color| ThemeConfig::new(base).color(color)));
        configs.extend(Radius::ALL.map(|radius| ThemeConfig::new(base).radius(radius)));
        for config in configs {
            let json = config.to_json();
            if let Err(e) = from_json(&json) {
                panic!("{config:?}: {e}\n{json}");
            }
        }
    }
}

#[test]
fn every_value_is_drawn_as_shadcn_writes_it() {
    for base in BaseColor::ALL {
        let theme = ThemeConfig::new(base).to_theme();
        let vars = base.vars();
        for name in COLOR_TOKENS {
            let (light, dark) = colors(&theme, name);
            assert_eq!(
                light,
                css(value(vars.light, name)),
                "{} light `{name}`",
                base.name()
            );
            assert_eq!(
                dark,
                css(value(vars.dark, name)),
                "{} dark `{name}`",
                base.name()
            );
        }
    }
}

#[test]
fn neutral_is_nsh_default_theme() {
    let ours = ThemeConfig::default().to_theme();
    let default = Theme::default();
    for name in COLOR_TOKENS {
        assert_eq!(colors(&ours, name), colors(&default, name), "`{name}`");
    }
    assert_eq!(ours.radius, default.radius);
}

#[test]
fn shadcn_values_spot_checks() {
    // shadcn's `zinc`, `slate` and `stone` (public/r/colors/*.json).
    let zinc = ThemeConfig::new(BaseColor::Zinc).to_theme();
    assert_eq!(zinc.primary.light, css("oklch(0.21 0.006 285.885)"));
    assert_eq!(zinc.primary.dark, css("oklch(0.92 0.004 286.32)"));
    let slate = ThemeConfig::new(BaseColor::Slate).to_theme();
    assert_eq!(slate.background.dark, css("oklch(0.129 0.042 264.695)"));
    assert_eq!(
        slate.muted_foreground.light,
        css("oklch(0.554 0.046 257.417)")
    );
    let stone = ThemeConfig::new(BaseColor::Stone).to_theme();
    assert_eq!(stone.border.light, css("oklch(0.923 0.003 48.717)"));
    assert_eq!(stone.border.dark, css("oklch(1 0 0 / 10%)"));
    let gray = ThemeConfig::new(BaseColor::Gray).to_theme();
    assert_eq!(gray.foreground.light, css("oklch(0.13 0.028 261.692)"));
}

#[test]
fn base_colors_differ() {
    let primaries: Vec<_> = BaseColor::ALL
        .map(|base| ThemeConfig::new(base).to_theme().primary.light)
        .to_vec();
    for (i, a) in primaries.iter().enumerate() {
        for b in &primaries[i + 1..] {
            assert_ne!(a, b);
        }
    }
}

#[test]
fn an_accent_goes_over_the_base_color() {
    let theme = ThemeConfig::new(BaseColor::Stone)
        .color(ThemeColor::Blue)
        .to_theme();
    assert_eq!(theme.primary.light, css("oklch(0.488 0.243 264.376)"));
    assert_eq!(theme.primary.dark, css("oklch(0.424 0.199 265.638)"));
    assert_eq!(theme.chart_1.light, css("oklch(0.809 0.105 251.813)"));
    // What the accent leaves is the base color's.
    assert_eq!(theme.background.dark, css("oklch(0.147 0.004 49.25)"));
    assert_eq!(theme.border.light, css("oklch(0.923 0.003 48.717)"));
}

#[test]
fn radius_and_its_derived_radii() {
    for radius in Radius::ALL {
        let theme = ThemeConfig::new(BaseColor::Neutral)
            .radius(radius)
            .to_theme();
        let r = radius.rem() * 16.0;
        assert_eq!(theme.radius.0, r, "{radius:?}");
        assert_eq!(
            theme.number("radius-sm"),
            Some((r - 4.0).max(0.0)),
            "{radius:?}"
        );
        assert_eq!(
            theme.number("radius-md"),
            Some((r - 2.0).max(0.0)),
            "{radius:?}"
        );
        assert_eq!(theme.number("radius-lg"), Some(r), "{radius:?}");
        assert_eq!(theme.number("radius-xl"), Some(r + 4.0), "{radius:?}");
    }
    let theme = ThemeConfig::default().radius_rem(0.3).to_theme();
    assert!((theme.radius.0 - 4.8).abs() < 1e-4);
}

/// The corner radius `class` draws with in `tw`.
fn corner_radius(tw: &nsh_core::tailwind::Theme, class: &str) -> f32 {
    use nsh_core::tailwind::{ClassEnvironment, ClassProps, Context, parse};
    let list = parse(tw, class);
    assert!(list.unknown().is_empty(), "{:?}", list.unknown());
    let group = |_: &str| 0;
    let cx = Context {
        env: ClassEnvironment::default(),
        window: nsh_core::Size {
            width: nsh_core::Points(880.0),
            height: nsh_core::Points(640.0),
        },
        rtl: false,
        states: 0,
        position: 0,
        group: &group,
    };
    let mut style = nsh_core::Style::default();
    list.apply(&cx, tw, &mut style, &mut ClassProps::default(), |_| {});
    style.view.border_radius.0
}

/// Since NSH 0.10 a theme's `radius-<step>` tokens are what `rounded-<step>`
/// draws with, as shadcn's `@theme inline` makes `--radius-md` what
/// `rounded-md` sets: the components follow `--radius`.
#[test]
fn rounded_steps_follow_the_radius() {
    for radius in Radius::ALL {
        let mut tw = nsh_core::tailwind::Theme::default();
        tw.set_tokens(
            ThemeConfig::new(BaseColor::Neutral)
                .radius(radius)
                .to_theme()
                .tokens(),
        );
        let r = radius.rem() * 16.0;
        for (class, want) in [
            ("rounded-sm", (r - 4.0).max(0.0)),
            ("rounded-md", (r - 2.0).max(0.0)),
            ("rounded-lg", r),
            ("rounded-xl", r + 4.0),
        ] {
            assert_eq!(corner_radius(&tw, class), want, "{radius:?} {class}");
        }
    }
}

#[test]
fn classes_naming_the_theme_tokens_are_known() {
    let mut tw = nsh_core::tailwind::Theme::default();
    tw.set_tokens(ThemeConfig::new(BaseColor::Slate).to_theme().tokens());
    for classes in [
        "bg-primary text-primary-foreground border-border ring-ring/50 bg-chart-3",
        "rounded-(--radius) rounded-(--radius-sm) rounded-(--radius-md) rounded-(--radius-lg) rounded-(--radius-xl)",
        "rounded-[calc(var(--radius)-5px)]",
    ] {
        let unknown: Vec<String> = nsh_core::tailwind::parse(&tw, classes)
            .unknown()
            .iter()
            .map(|c| c.to_string())
            .collect();
        assert!(unknown.is_empty(), "{unknown:?}");
    }
}

#[test]
fn names_round_trip() {
    for base in BaseColor::ALL {
        assert_eq!(BaseColor::from_name(base.name()), Some(base));
        assert!(!base.title().is_empty());
    }
    for color in ThemeColor::ALL {
        assert_eq!(ThemeColor::from_name(color.name()), Some(color));
    }
    for radius in Radius::ALL {
        assert_eq!(Radius::from_name(radius.name()), Some(radius));
    }
    assert_eq!(BaseColor::from_name("purple"), None);
}

/// A theme as shadcn's theme editor ("Copy code") writes it: zinc.
const ZINC_CSS: &str = r#"
@import "tailwindcss";
@import "tw-animate-css";

@custom-variant dark (&:is(.dark *));

:root {
  --radius: 0.5rem;
  --background: oklch(1 0 0);
  --foreground: oklch(0.141 0.005 285.823); /* zinc-950 */
  --primary: oklch(0.21 0.006 285.885);
  --primary-foreground: oklch(0.985 0 0);
  --border: oklch(0.92 0.004 286.32);
  --ring: var(--primary);
}

.dark {
  --background: oklch(0.141 0.005 285.823);
  --foreground: oklch(0.985 0 0);
  --primary: oklch(0.92 0.004 286.32);
  --border: oklch(1 0 0 / 10%);
}

@theme inline {
  --radius-sm: calc(var(--radius) - 4px);
  --radius-md: calc(var(--radius) - 2px);
  --color-background: var(--background);
  --color-primary: var(--primary);
}

@layer base {
  * {
    @apply border-border outline-ring/50;
  }
  body {
    @apply bg-background text-foreground;
  }
}
"#;

#[test]
fn a_css_theme_reads_as_its_variables() {
    let theme = from_css(ZINC_CSS).unwrap();
    assert_eq!(theme.radius.0, 8.0);
    assert_eq!(theme.number("radius-md"), Some(6.0));
    assert_eq!(theme.primary.light, css("oklch(0.21 0.006 285.885)"));
    assert_eq!(theme.primary.dark, css("oklch(0.92 0.004 286.32)"));
    assert_eq!(theme.border.dark, css("oklch(1 0 0 / 10%)"));
    // `.dark` leaves it out: `:root`'s value is both's, as in CSS.
    assert_eq!(theme.primary_foreground.dark, css("oklch(0.985 0 0)"));
    // `var()` names another variable.
    assert_eq!(theme.ring.light, theme.primary.light);
    assert_eq!(theme.ring.dark, theme.primary.dark);
    // What it does not set is shadcn's neutral.
    assert_eq!(theme.muted, Theme::default().muted);
}

/// `--radius: 0` makes `calc(var(--radius) - 4px)` negative, which a
/// browser draws as no radius: so does the theme, and `rounded-sm` stays
/// a class NSH knows.
#[test]
fn a_css_theme_without_radius_draws_square_corners() {
    let theme = from_css(&ZINC_CSS.replace("--radius: 0.5rem", "--radius: 0rem")).unwrap();
    assert_eq!(theme.number("radius-sm"), Some(0.0));
    assert_eq!(theme.number("radius-md"), Some(0.0));
    let mut tw = nsh_core::tailwind::Theme::default();
    tw.set_tokens(theme.tokens());
    assert_eq!(corner_radius(&tw, "rounded-sm"), 0.0);
    assert_eq!(corner_radius(&tw, "rounded-md"), 0.0);
}

#[test]
fn a_css_theme_inside_layer_base_reads_too() {
    let css_text = "@layer base { :root { --primary: oklch(0.5 0.2 250); } .dark { --primary: oklch(0.7 0.1 250); } }";
    let theme = from_css(css_text).unwrap();
    assert_eq!(theme.primary.light, css("oklch(0.5 0.2 250)"));
    assert_eq!(theme.primary.dark, css("oklch(0.7 0.1 250)"));
}

#[test]
fn what_nsh_cannot_read_is_an_error_that_names_it() {
    for bad in [
        "not-a-color(1)",
        "#zzz",
        "light-dark(red, blue)",
        "0 1px 3px hsl(0 0% 0%)",
    ] {
        let err = from_css(&format!(":root {{ --primary: {bad}; }}")).unwrap_err();
        assert!(err.0.contains("primary"), "{bad}: {err}");
    }
    // What is no token of shadcn's and no color or length NSH reads (a
    // shadow, tweakcn's `--spacing`) is not drawn with, and left out.
    from_css(":root { --shadow-sm: 0 1px 3px 0px hsl(0 0% 0% / 0.10); --spacing: 0.25rem; }")
        .unwrap();
    assert!(from_css("body { color: red; }").is_err());
    assert!(from_css(":root { --primary: red; ").is_err());
    assert!(from_json("not json").is_err());
}

#[test]
fn css_values_are_escaped_in_json() {
    let json = css_to_json(r#":root { --font-sans: "Inter", sans-serif; }"#).unwrap();
    assert!(
        json.contains(r#""font-sans": "\"Inter\", sans-serif""#),
        "{json}"
    );
    let theme = from_json(&json).unwrap();
    assert_eq!(theme.font_sans.as_deref(), Some("Inter"));
}

#[test]
fn shadcn_v3_hsl_channels_read_as_hsl() {
    // shadcn's themes before Tailwind 4 (`hsl(var(--primary))` in the
    // Tailwind config).
    let theme =
        from_css(":root { --primary: 222.2 47.4% 11.2%; } .dark { --primary: 210 40% 98%; }")
            .unwrap();
    assert_eq!(theme.primary.light, css("hsl(222.2 47.4% 11.2%)"));
    assert_eq!(theme.primary.dark, css("hsl(210 40% 98%)"));
    let theme = from_json(r#"{ "cssVars": { "light": { "ring": "215 20.2% 65.1%" } } }"#).unwrap();
    assert_eq!(theme.ring.light, css("hsl(215 20.2% 65.1%)"));
}
