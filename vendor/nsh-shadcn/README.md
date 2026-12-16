# nsh-shadcn

[![nsh-shadcn: shadcn/ui, drawn natively](https://caoxing9.github.io/nsh-shadcn/og.png)](https://caoxing9.github.io/nsh-shadcn/)

[shadcn/ui](https://ui.shadcn.com) for [NSH (Native Shell)](https://nsh.dev), in Rust: the same components, variants,
sizes and look, drawn with native views on macOS, iOS, Android, Windows, Linux and the web.

It is an [nshm](https://nsh.dev/docs/nshm.md): one Rust crate that a Rust app calls and a TSX app imports.

**Live demo and docs: <https://caoxing9.github.io/nsh-shadcn/>**: every component running in the browser on NSH's web
runtime, with how to use it.

> Status: every component of shadcn/ui's new-york-v4 registry except `form` (it is react-hook-form), each checked
> against shadcn's own rendering in light and dark. See [DESIGN.md](https://github.com/caoxing9/nsh-shadcn/blob/main/DESIGN.md) for how a component is ported and
> verified, and each component's module doc for where NSH differs from the browser.

## In a Rust app

```rust
use nsh_core::prelude::*;
use nsh_shadcn as ui;

#[component]
fn Toolbar() -> impl IntoElement {
    view()
        .flex_row()
        .gap_2()
        .child(ui::button("Save").on_press(|| {}))
        .child(ui::button("Cancel").outline())
        .child(ui::button("Delete").destructive().sm())
}
```

## Install

```sh
cargo add nsh-shadcn   # a Rust app
nsh add nsh-shadcn     # any NSH app, TSX included
```

## In a TSX app

```tsx
import { mount, signal, View } from "nsh";
import { Button, Card, CardContent, CardHeader, CardTitle, Field, FieldLabel, Input, Toaster, toast } from "nsh-shadcn";

function App() {
  const name = signal("Ada");
  return (
    <View class="flex-1 bg-background text-foreground p-6">
      <Card>
        <CardHeader>
          <CardTitle title="Profile" />
        </CardHeader>
        <CardContent>
          <Field>
            <FieldLabel label="Name" />
            <Input value={name()} onChange={(e) => name.set(e.value)} />
          </Field>
          <Button label="Save" size="sm" onPress={() => toast.success("Saved", { description: name() })} />
        </CardContent>
      </Card>
      <Toaster />
    </View>
  );
}

mount(App);
```

Props and values are shadcn's (`variant="outline"`, `size="icon-sm"`); a component's text is a prop (`label`,
`title`, `text`) since NSH shows text only in a `<Text>`. [`examples/tsx`](https://github.com/caoxing9/nsh-shadcn/tree/main/examples/tsx) is a runnable app (a
settings screen with tabs, a form, a select, switches, a dialog, a dropdown menu, toasts and dark mode, with its UI
test) and lists every difference from shadcn's React API. To start an app:

```sh
nsh init my-app --template ts && cd my-app && nsh add nsh-shadcn
```

## Theming

shadcn's themes, while the app runs (`nsh_shadcn::theme`): a base color (`neutral`, `stone`, `zinc`, `gray`, `slate`,
`mauve`, `olive`, `mist`, `taupe`), an accent theme over it (`blue`, `rose`, …, the "Theme" of shadcn's picker) and a
`--radius`, with shadcn's exact oklch values for light and dark; or a theme of your own, as shadcn's theme editor or
tweakcn exports it (CSS or JSON).

```rust
use nsh_shadcn::theme::{self, BaseColor, Radius, ThemeColor, ThemeConfig};

ThemeConfig::new(BaseColor::Zinc).color(ThemeColor::Blue).radius(Radius::Large).apply();
theme::apply_css(include_str!("theme.css"))?; // `:root { --primary: oklch(…); … } .dark { … }`
```

Every component follows at once, in both appearances. A fixed theme can also go in `nsh.json`'s `"theme"`
(`ThemeConfig::to_json()` writes one), and a TSX app sets one with NSH's `setTheme(json)`. In NSH 0.9 `--radius`
reaches `rounded-(--radius…)` classes and `theme().radius`, not the components' `rounded-md` (see DESIGN.md).

## Components

| Family | Components |
|---|---|
| Actions | Button, Button Group, Toggle, Toggle Group |
| Basics | Alert, Aspect Ratio, Avatar, Badge, Breadcrumb, Card, Empty, Item, Kbd, Label, Pagination, Progress, Separator, Skeleton, Spinner, Table, Data Table² |
| Forms | Checkbox, Field, Input, Input Group, Input OTP, Native Select, Radio Group, Slider, Switch, Textarea |
| Overlays | Alert Dialog, Dialog, Drawer, Hover Card, Popover, Sheet, Sonner (toasts), Tooltip |
| Menus | Combobox, Command, Context Menu, Dropdown Menu, Menubar, Navigation Menu¹, Select |
| Layout | Accordion, Calendar, Carousel, Chart, Collapsible, Resizable, Scroll Area, Sidebar¹, Tabs |
| Chat | Attachment, Bubble, Marker, Message, Message Scroller, Direction |

¹ Partial. Navigation Menu opens on press (no hover-open, shared viewport or indicator). Sidebar has no mobile sheet,
collapsed-state tooltips or menu badges.

² Data Table is shadcn's guide, not a component: a gallery page composing Table, Checkbox, Dropdown Menu, Input and
Button, on `DataTableState`, a small headless state (sort, filters, column visibility, selection, pages) in place of
TanStack Table.

Not ported: `form` (a react-hook-form wrapper; Field covers the layout).

## Blocks

[`examples/blocks`](https://github.com/caoxing9/nsh-shadcn/tree/main/examples/blocks): shadcn/ui's blocks, full-window
templates built with these components only: `login-01` (a login form) and `sidebar-07` (an app shell whose sidebar
collapses to icons, with a team switcher, collapsible navigation, project actions and a user menu). `cd examples/blocks
&& nsh run`; `mod+]` shows the next block.

Compositions, as in shadcn (no component of their own; the gallery shows them): Date Picker (Popover and
Calendar), Typography (classes on text).

## FAQ

**Is there a shadcn/ui for Rust?** This is one: shadcn/ui's new-york-v4 components with shadcn's own class strings,
variants and sizes, as a Rust crate (`cargo add nsh-shadcn`).

**Does it run in a web view?** No. NSH draws native views (AppKit, UIKit, Android views, Win32, GTK 4); on the web,
NSH's web runtime draws them in the page. Tailwind classes are parsed by NSH, not by a browser.

**Can I use it from TypeScript/TSX?** Yes: it is an nshm, so a TSX app on NSH imports it
(`import { Button } from "nsh-shadcn"`) with props named as shadcn's, in camelCase.

**How close is it to shadcn/ui?** Each component is rendered next to shadcn's own markup in a browser, in light and
dark, and compared ([DESIGN.md](https://github.com/caoxing9/nsh-shadcn/blob/main/DESIGN.md)). Where NSH cannot do what
CSS does, the component's docs page lists the difference.

**Can I theme it?** Yes, with shadcn's tokens: shadcn's base colors and accent themes from Rust while the app runs
([Theming](#theming)), a theme exported from shadcn's theme editor or tweakcn (CSS or JSON), or `"theme"` in `nsh.json`
set to a file of shadcn `cssVars`.

## The docs site

`tools/site.sh` builds it in `site/`: the gallery's web build (`nsh package --target web`) and a page per component
(`components/<id>/`) that runs it live, with `sitemap.xml`, [`llms.txt`](https://caoxing9.github.io/nsh-shadcn/llms.txt)
and `llms-full.txt` for search engines and LLMs. It needs an LLVM with wasm32 support on `PATH` (macOS:
`brew install llvm`).

To publish it, commit `site/` to the `gh-pages` branch. Once GitHub Pages has built it, `python3 tools/indexnow.py`
tells Bing and the other IndexNow engines about every page.

## License

MIT. The components' class strings come from shadcn/ui (MIT, © shadcn); see [LICENSE](https://github.com/caoxing9/nsh-shadcn/blob/main/LICENSE).
