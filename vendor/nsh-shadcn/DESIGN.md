# nsh-shadcn design

shadcn/ui for NSH (Native Shell), in Rust: every component of shadcn's
`new-york-v4` registry with the same props, variants, sizes and look. One
crate, an nshm: Rust apps call the components, TSX apps import them
(`#[native_module("nsh-shadcn")]`). `nsh-base` owns behavior (focus,
keyboard, popups, accessibility); this crate owns the presentation.

## The rule: shadcn's classes, word for word

A component draws with the Tailwind class strings of its shadcn source
(`apps/v4/registry/new-york-v4/ui/<name>.tsx`), applied with `.app_class(..)`.
NSH parses Tailwind 4 natively and its default theme is shadcn's neutral
tokens, so the same strings give the same look, and a shadcn update is a diff
of strings. Typed style methods are used only where a class cannot say it.

Where NSH has no equivalent, the class string changes, and the component's
module doc lists each change. The known ones:

| shadcn | NSH | Why |
|---|---|---|
| `border` (color from the global `* { @apply border-border }`) | `border border-border` | NSH has no global rules |
| `[&_svg]:…`, `has-[>svg]:…`, other descendant selectors | a prop of the component (`icon`, …) | no descendant selectors |
| `data-[state=open]:…` | `aria-expanded:…` / `data-<name>:` | NSH has the boolean data form only |
| `aria-invalid:…` | an `invalid` prop | NSH has no such state |
| `peer-*`, `before:`, `after:` | an element of the component | not supported |
| `animate-in fade-in-0 zoom-in-95` (tw-animate-css) | NSH's popup transitions | no keyframe utilities |

What the port taught, true of every component:

- **Inherited text size.** NSH's default text is 14 points; a browser body is 16px with a 1.5 line height, which
  shadcn text without a size class inherits. A component whose text relies on that inheritance sets `text-base`.
- **Flex items don't shrink.** NSH (like Yoga) defaults `flex-shrink` to 0; text in a row that must wrap or truncate
  gets `shrink` / `min-w-0`. A `flex-1` item adds no width to a `w-fit` parent: use `flex-auto` there.
- **No `calc()`, viewport units or arbitrary property lists.** `calc(...)` lengths become the fixed lengths they
  compute to, `vh` becomes `%`, `transition-[color,box-shadow]` becomes `transition` (colors, opacity, shadows —
  the focus ring is a shadow — and transforms).
- **No child or sibling selectors.** `has-*`, `group-has-*`, `*:`, `[&_…]`, `peer-*` become props, or a context the
  parent provides and its parts read (a part registering itself with a counter when the parent must know it is there).
- **Radix states** become NSH's: `data-[state=open]` → `aria-expanded:` (or the component's open state),
  `data-[state=checked|on]` → `checked:` / `aria-pressed:`, `data-[highlighted]` → `focus:`, `data-[disabled]` →
  `disabled:`, `data-[state=active]` → `selected:`. Boolean `data-<name>:` and `group-data-<name>/<group>:` work.
- **Variant order differs:** NSH sorts breakpoints (`sm:`, `md:`) after `group-*` / `data-*` variants.
- **nsh-base trigger slots wrap their content.** The wrapper gets the press, focus and `aria-expanded`: a Button in
  a trigger slot takes the press itself (nothing opens), and state variants on the slot content never fire. Triggers
  are plain views drawn with Button's classes; open-state looks come from the component's open state.
- **Enter/exit animations** (tw-animate-css `animate-in …`) are NSH's popup, modal and sheet transitions: popups use
  `opacity-0 scale-95` plus an 8-point slide from the side, over 150 ms.
- **Reference pages resolve class conflicts as tailwind-merge does.** A browser applies conflicting classes by CSS
  order, not by position, so `tools/reference/<id>.html` writes the merged class list.

Every component has a unit test that parses all its class strings with NSH's
own parser (`nsh_core::tailwind::parse`, on the default theme) and fails on
any class NSH does not know: an unknown class would otherwise be dropped at
run time with a log line.

## API

- `src/ui/<family>/<name>.rs`: one `#[component]` per shadcn part, its props named
  as shadcn's (`variant`, `size`, `disabled`, …), its enums `PropEnum`s whose
  variants are shadcn's values (`ButtonSize::IconSm` is `"icon-sm"`). Every
  public enum is `#[non_exhaustive]`.
- `src/lib.rs`: a constructor per component taking its required content
  (`button("Save")`), and the component's types.
- Shorthands for enum props are inherent methods: `.outline()`, `.sm()`.
- The app restyles a component with `.app_class("…")`, as `className` in
  shadcn: its classes come after the component's, and in one class string the
  later class wins (no `tailwind-merge` needed).

## Theming

NSH's theme is shadcn's tokens: `nsh_base::Theme`, read from shadcn's `cssVars` JSON (the registry item format of
shadcn's themes and tweakcn), each color with a light and a dark value. An app replaces it while it runs with
`set_tokens` (TSX: `setTheme`), and every class naming a token (`bg-primary`, `border-border`, `ring-ring/50`) and
every binding reading `nsh_base::theme()` follows, natively, in both appearances. So `src/theme/` is data, not a
mechanism of its own:

- `ThemeConfig` builds a theme file from shadcn's values, as shadcn's `buildTheme` does: a base color's `cssVars`, an
  accent theme's over them, and `--radius`. `src/theme/data.rs` is written by `tools/themes.py` from shadcn's
  repository: the base colors are the `cssVarsV4` of `apps/v4/public/r/colors/<name>.json` (what `shadcn init` writes),
  the accents those of `apps/v4/registry/themes.ts`. A shadcn update is a run of the script.
- `theme::from_css` reads a theme as shadcn's theme editor exports it (`:root { … } .dark { … }`, `@theme inline`'s
  derived radii) by writing it as that JSON. Values NSH cannot read as a color for one of shadcn's color tokens are an
  error naming them (NSH alone would drop them silently); shadcn v3's HSL channels (`222.2 47.4% 11.2%`) are read as
  `hsl(…)`; variables NSH draws nothing with (`--shadow-*`, `--spacing`) are left out.

What NSH 0.9 cannot do here:

- **`rounded-sm|md|lg|xl` do not follow `--radius`.** In shadcn they are `calc(var(--radius) ± n)` (`@theme inline`);
  in NSH they are Tailwind's radius scale, fixed when the app is built (`nsh.json` `"tailwind"`, an internal root prop
  with no public API to change it while the app runs). So the components keep their corners when `--radius` changes,
  and with the default `0.625rem` NSH's `rounded-md` is Tailwind's 6 points where shadcn's is 8 px. `--radius`
  reaches `rounded-(--radius)`, `rounded-[calc(var(--radius)-5px)]` and `theme().radius`; a theme here adds shadcn's
  derived radii as tokens (`radius-sm`, `radius-md`, `radius-lg`, `radius-xl`), which `rounded-(--radius-md)` names.
  Making the components follow means writing their `rounded-md` as `rounded-(--radius-md)`, with those tokens in
  NSH's default theme (else the class is unknown and dropped): a change to every component, not done here.
- **Replacing, not layering.** `set_tokens` replaces the app's own `nsh.json` theme while the app runs; tokens of the
  app's own that the new theme does not have are gone until it sets them again.

## Verifying a component: side by side with shadcn

1. `examples/gallery` shows the component as shadcn's docs do, with a
   light/dark switch.
2. `tools/reference.py <component>` writes `reference/<component>.html`:
   the same layout with shadcn's exact classes and theme on Tailwind 4 in a
   browser. A browser at 880×640, device scale 2, saves
   `reference/<component>-{light,dark}.png`.
3. `cd examples/gallery && nsh test --target macos` saves
   `screenshots/<component>-{light,dark}.png` from a real macOS window.
4. `reference/compare.html?c=<component>` shows both and their difference
   (black is identical).

Known residue that is not the component's: text widths differ by fractions of
a point between Chrome and CoreText, and colors outside sRGB (the light
`destructive`) are drawn in Display P3 by Chrome and clipped to sRGB by NSH.
