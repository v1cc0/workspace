//! The sidebar, after shadcn/ui's `sidebar.tsx` (new-york-v4):
//! [`SidebarProvider`], [`Sidebar`], [`SidebarHeader`], [`SidebarContent`],
//! [`SidebarFooter`], [`SidebarGroup`], [`SidebarGroupLabel`],
//! [`SidebarGroupContent`], [`SidebarMenu`], [`SidebarMenuItem`],
//! [`SidebarMenuButton`], [`SidebarMenuAction`], [`SidebarMenuSub`],
//! [`SidebarMenuSubItem`], [`SidebarMenuSubButton`], [`SidebarSeparator`],
//! [`SidebarTrigger`], [`SidebarRail`] and [`SidebarInset`], and
//! [`use_sidebar`]. It collapses off the canvas or to its icons, with
//! `mod+b`, its trigger or its rail.
//!
//! The classes are shadcn's, word for word, except where NSH has no such
//! class or the parts differ:
//!
//! - `group-data-[collapsible=…]`, `group-data-[variant=…]`,
//!   `group-data-[side=…]` and `peer-data-[…]` read the sidebar's state,
//!   which its parts know through context: each picks the classes of the
//!   state it is in.
//! - The CSS variables are written out (NSH has no `calc()`):
//!   `w-(--sidebar-width)` is `w-[256px]` (16rem), `--sidebar-width-icon`
//!   48 points, `calc(var(--sidebar-width-icon)+(--spacing(4)))` 64 and
//!   its `+2px` 66, `left-[calc(var(--sidebar-width)*-1)]` `left-[-256px]`.
//! - The sidebar's container is `fixed inset-y-0 h-svh` in shadcn: placed
//!   in the window. Here it is `absolute inset-y-0` in the sidebar, so the
//!   sidebar sits where its provider is laid out, and the provider clips
//!   (`overflow-hidden`) the sidebar that slides off the canvas.
//! - `md:block` / `md:flex` (the desktop layout) are always on: there is
//!   no mobile sheet (shadcn's `Sheet` under 768 points) and no
//!   `isMobile`.
//! - `transition-[width]`, `transition-[left,right,width]`,
//!   `transition-[margin,opacity]` and `transition-[width,height,padding]`:
//!   NSH's transitions do not animate layout, so the widths, margins and
//!   paddings change at once; the label's `opacity` fades (`transition`).
//! - `size-8!`, `p-2!`, `p-0!` of a collapsed sidebar's buttons are these
//!   classes' `!` forms.
//! - `border` (the global border color) is `border-border`.
//! - `[&>svg]:size-4` and `[&>span:last-child]:truncate` are the button's
//!   `icon` (`size-4 shrink-0`) and its label's `truncate` (with
//!   `min-w-0 shrink`: NSH's flex items do not shrink by default).
//! - `SidebarMenuButton`'s `tooltip` (shown while collapsed) is left out:
//!   tooltips are another family's.
//! - `peer`, `peer/menu-button` are left out: NSH has no `peer-*` variants
//!   (the parts read the state instead). A [`SidebarMenuItem`] tells its
//!   button and action about each other: the button's
//!   `group-has-data-[sidebar=menu-action]/menu-item:pr-8` applies while an
//!   action is in its item, and the action's `peer-data-[size=…]/menu-button:top-*`
//!   and `peer-data-[active=true]/menu-button:text-sidebar-accent-foreground`
//!   follow the button's `size` and `isActive`.
//!   `peer-hover/menu-button:text-sidebar-accent-foreground` is left out.
//! - `SidebarMenuAction`: `md:opacity-0` (`showOnHover`) is `opacity-0`,
//!   written before the `group-focus-within/menu-item:` and
//!   `group-hover/menu-item:opacity-100` it gives way to (in CSS those win
//!   by specificity); `data-[state=open]:opacity-100` (its menu open) is the
//!   app's class; `after:absolute after:-inset-2 md:after:hidden` (a hit
//!   area on phones) is left out. Its content is its children: an `icon`,
//!   or a menu whose trigger is the icon (shadcn's
//!   `<DropdownMenuTrigger asChild><SidebarMenuAction>`): the menu's trigger
//!   takes the presses inside it.
//! - `SidebarMenuButton`'s `in_trigger` is shadcn's
//!   `<CollapsibleTrigger asChild>` / `<DropdownMenuTrigger asChild>`
//!   around it: NSH gives a press to the innermost view that takes presses,
//!   so a button inside a trigger takes none (and is no button for screen
//!   readers): the trigger around it does. Its `data-[state=open]:` looks
//!   are the app's classes, from the menu's open state.
//! - `SidebarMenuSubButton` is an `<a>`: a view with the link role and a
//!   `press` event; `aria-disabled:` is `disabled:`. `[&>svg]:…` is its
//!   `icon`, `[&>span:last-child]:truncate` its label's.
//! - `SidebarRail`: `hidden … sm:flex` is `flex`; its `after:` line is a
//!   view inside it, shown on hover through `group-hover/rail:` (the rail is
//!   `group/rail`); `in-data-[side=…]:cursor-*` and the
//!   `[[data-side=…][data-state=collapsed]_&]:cursor-*` /
//!   `[[data-side=…][data-collapsible=offcanvas]_&]:…` selectors read the
//!   sidebar's state. The rail straddles the sidebar's edge; NSH (as
//!   AppKit) takes presses only inside the sidebar, so the half over the
//!   content does not take them.
//! - [`use_sidebar`] is shadcn's `useSidebar()` without `isMobile`,
//!   `openMobile` and `setOpenMobile` (there is no mobile sheet).
//! - `min-h-svh` is the provider's, as shadcn's; an app that places it in
//!   a box gives it the box's height (`.app_class("!min-h-0 h-full")`: a later `min-h-0` alone does not
//!   win over `min-h-svh` in NSH).

use std::rc::Rc;

use nsh_core::prelude::*;

use crate::cn::cn;
use crate::icon::{IconName, icon};
use crate::ui::button::{ButtonSize, ButtonVariant};

/// Which edge the sidebar is on: shadcn's `side`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PropEnum)]
#[non_exhaustive]
pub enum SidebarSide {
    /// The left edge.
    #[default]
    Left,
    /// The right edge.
    Right,
}

/// How the sidebar looks: shadcn's `variant`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PropEnum)]
#[non_exhaustive]
pub enum SidebarVariant {
    /// Flush with the edge, a border on its inner side.
    #[default]
    Sidebar,
    /// A floating card.
    Floating,
    /// Beside an inset content card.
    Inset,
}

/// How the sidebar collapses: shadcn's `collapsible`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PropEnum)]
#[non_exhaustive]
pub enum SidebarCollapsible {
    /// It slides off the canvas.
    #[default]
    Offcanvas,
    /// It narrows to its icons.
    Icon,
    /// It does not collapse.
    None,
}

/// How big a menu button is: shadcn's `size` of `SidebarMenuButton`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PropEnum)]
#[non_exhaustive]
pub enum SidebarMenuButtonSize {
    /// 32 points tall.
    #[default]
    Default,
    /// 28 points tall, extra small text.
    Sm,
    /// 48 points tall.
    Lg,
}

/// How a menu button looks: shadcn's `variant` of `SidebarMenuButton`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PropEnum)]
#[non_exhaustive]
pub enum SidebarMenuButtonVariant {
    /// No fill until hovered.
    #[default]
    Default,
    /// On the background, a ring around it.
    Outline,
}

/// How big a sub-menu button is: shadcn's `size` of `SidebarMenuSubButton`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PropEnum)]
#[non_exhaustive]
pub enum SidebarMenuSubButtonSize {
    /// Extra small text.
    Sm,
    /// Small text.
    #[default]
    Md,
}

/// The sidebar's state, which every part reads: shadcn's `useSidebar()`.
#[derive(Clone)]
struct SidebarContext {
    open: Memo<bool>,
    set_open: Rc<dyn Fn(bool)>,
    side: Signal<SidebarSide>,
    variant: Signal<SidebarVariant>,
    collapsible: Signal<SidebarCollapsible>,
}

impl SidebarContext {
    fn find() -> Option<Self> {
        use_context::<SidebarContext>()
    }
    fn toggle(&self) {
        (self.set_open)(!self.open.get_untracked());
    }
}

/// Whether a sidebar is expanded: shadcn's `state` of `useSidebar()`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SidebarState {
    /// Open.
    Expanded,
    /// Collapsed, off the canvas or to its icons.
    Collapsed,
}

/// A sidebar's state and what changes it, for a component inside its
/// [`SidebarProvider`]: shadcn's `useSidebar()`. Its getters are tracked:
/// read in a closure (a class, a `dynamic`), they follow the sidebar.
#[derive(Clone)]
pub struct UseSidebar {
    ctx: SidebarContext,
}

impl UseSidebar {
    /// `expanded` or `collapsed`.
    pub fn state(&self) -> SidebarState {
        if self.ctx.open.get() {
            SidebarState::Expanded
        } else {
            SidebarState::Collapsed
        }
    }
    /// Open (expanded).
    pub fn open(&self) -> bool {
        self.ctx.open.get()
    }
    /// Opens or collapses it.
    pub fn set_open(&self, open: bool) {
        (self.ctx.set_open)(open);
    }
    /// Opens it while collapsed, collapses it while open.
    pub fn toggle_sidebar(&self) {
        self.ctx.toggle();
    }
    /// How it collapsed, while collapsed (`None` while open or when it
    /// does not collapse): the sidebar's `data-collapsible`, which shadcn's
    /// `group-data-[collapsible=icon]:` reads.
    pub fn collapsible(&self) -> Option<SidebarCollapsible> {
        state(&Some(self.ctx.clone())).collapsed()
    }
}

/// The sidebar of the [`SidebarProvider`] around the component calling it
/// (shadcn's `useSidebar()`); `None` outside one. Call it in a component's
/// body, as a hook.
pub fn use_sidebar() -> Option<UseSidebar> {
    SidebarContext::find().map(|ctx| UseSidebar { ctx })
}

/// What a [`SidebarMenuItem`]'s button and action know of each other
/// (shadcn's `group-has-*` and `peer-data-*` selectors).
#[derive(Clone, Copy)]
struct MenuItemContext {
    /// Actions in the item.
    actions: Signal<u32>,
    /// The button's size.
    size: Signal<SidebarMenuButtonSize>,
    /// The button is active.
    active: Signal<bool>,
}

/// The sidebar's state as a part reads it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct State {
    pub(crate) open: bool,
    pub(crate) side: SidebarSide,
    pub(crate) variant: SidebarVariant,
    pub(crate) collapsible: SidebarCollapsible,
}

impl State {
    /// `data-collapsible`: how it collapsed, while collapsed.
    fn collapsed(self) -> Option<SidebarCollapsible> {
        (!self.open && self.collapsible != SidebarCollapsible::None).then_some(self.collapsible)
    }
    fn icon(self) -> bool {
        self.collapsed() == Some(SidebarCollapsible::Icon)
    }
    fn offcanvas(self) -> bool {
        self.collapsed() == Some(SidebarCollapsible::Offcanvas)
    }
    fn boxed(self) -> bool {
        matches!(self.variant, SidebarVariant::Floating | SidebarVariant::Inset)
    }
}

fn state(ctx: &Option<SidebarContext>) -> State {
    ctx.as_ref().map_or(State { open: true, ..State::default() }, |c| State {
        open: c.open.get(),
        side: c.side.get(),
        variant: c.variant.get(),
        collapsible: c.collapsible.get(),
    })
}

/// shadcn's `SidebarProvider` wrapper.
pub(crate) fn wrapper_classes(state: State) -> SharedString {
    cn([
        "flex min-h-svh w-full overflow-hidden",
        if state.variant == SidebarVariant::Inset { "bg-sidebar" } else { "" },
    ])
}

/// shadcn's `Sidebar` with `collapsible="none"`.
pub(crate) const STATIC: &str = "flex h-full w-[256px] flex-col bg-sidebar text-sidebar-foreground";
/// shadcn's outer `Sidebar` element (`md:block`).
pub(crate) const OUTER: &str = "group block text-sidebar-foreground relative";

/// shadcn's `sidebar-gap`: the room the sidebar takes in the layout.
pub(crate) fn gap_classes(state: State) -> SharedString {
    cn([
        "relative w-[256px] bg-transparent duration-200 ease-linear",
        if state.offcanvas() { "w-0" } else { "" },
        match (state.icon(), state.boxed()) {
            (true, true) => "w-[64px]",
            (true, false) => "w-[48px]",
            _ => "",
        },
    ])
}

/// shadcn's `sidebar-container`.
pub(crate) fn container_classes(state: State) -> SharedString {
    cn([
        "absolute inset-y-0 z-10 h-full w-[256px] duration-200 ease-linear flex",
        match (state.side, state.offcanvas()) {
            (SidebarSide::Left, false) => "left-0",
            (SidebarSide::Left, true) => "left-[-256px]",
            (SidebarSide::Right, false) => "right-0",
            (SidebarSide::Right, true) => "right-[-256px]",
        },
        match (state.boxed(), state.icon(), state.side) {
            (true, true, _) => "p-2 w-[66px]",
            (true, false, _) => "p-2",
            (false, icon, side) => match (icon, side) {
                (true, SidebarSide::Left) => "w-[48px] border-r border-border",
                (true, SidebarSide::Right) => "w-[48px] border-l border-border",
                (false, SidebarSide::Left) => "border-r border-border",
                (false, SidebarSide::Right) => "border-l border-border",
            },
        },
    ])
}

/// shadcn's `sidebar-inner`.
pub(crate) fn inner_classes(state: State) -> SharedString {
    cn([
        "flex h-full w-full flex-col bg-sidebar",
        if state.variant == SidebarVariant::Floating {
            "rounded-lg border border-sidebar-border shadow-sm"
        } else {
            ""
        },
    ])
}

/// shadcn's `SidebarInset`.
pub(crate) fn inset_classes(state: State) -> SharedString {
    cn([
        "relative flex w-full flex-1 flex-col bg-background",
        match (state.variant == SidebarVariant::Inset, state.open) {
            (true, true) => "m-2 ml-0 rounded-xl shadow-sm",
            (true, false) => "m-2 ml-0 rounded-xl shadow-sm ml-2",
            _ => "",
        },
    ])
}

pub(crate) const HEADER: &str = "flex flex-col gap-2 p-2";
pub(crate) const FOOTER: &str = "flex flex-col gap-2 p-2";
pub(crate) const SEPARATOR: &str = "shrink-0 h-px w-full mx-2 w-auto bg-sidebar-border";
pub(crate) const GROUP: &str = "relative flex w-full min-w-0 flex-col p-2";
pub(crate) const GROUP_CONTENT: &str = "w-full text-sm";
pub(crate) const MENU: &str = "flex w-full min-w-0 flex-col gap-1";
pub(crate) const MENU_ITEM: &str = "group/menu-item relative";

/// shadcn's `SidebarContent`.
pub(crate) fn content_classes(state: State) -> SharedString {
    cn([
        "flex min-h-0 flex-1 flex-col gap-2",
        if state.icon() { "overflow-hidden" } else { "" },
    ])
}

/// shadcn's `SidebarGroupLabel`.
pub(crate) fn group_label_classes(state: State) -> SharedString {
    cn([
        "flex h-8 shrink-0 items-center rounded-md px-2 text-xs font-medium \
         text-sidebar-foreground/70 ring-sidebar-ring outline-hidden transition duration-200 \
         ease-linear focus-visible:ring-2",
        if state.icon() { "-mt-8 opacity-0" } else { "" },
    ])
}

/// shadcn's `sidebarMenuButtonVariants`, active or not, with an action
/// beside it in its item or not.
pub(crate) fn menu_button_classes(
    variant: SidebarMenuButtonVariant,
    size: SidebarMenuButtonSize,
    active: bool,
    has_action: bool,
    state: State,
) -> SharedString {
    cn([
        "flex w-full items-center gap-2 overflow-hidden rounded-md p-2 text-left text-sm \
         ring-sidebar-ring outline-hidden hover:bg-sidebar-accent \
         hover:text-sidebar-accent-foreground focus-visible:ring-2 active:bg-sidebar-accent \
         active:text-sidebar-accent-foreground disabled:pointer-events-none disabled:opacity-50 \
         aria-expanded:hover:bg-sidebar-accent aria-expanded:hover:text-sidebar-accent-foreground",
        if has_action { "pr-8" } else { "" },
        if state.icon() { "size-8! p-2!" } else { "" },
        if active {
            "bg-sidebar-accent font-medium text-sidebar-accent-foreground"
        } else {
            ""
        },
        match variant {
            SidebarMenuButtonVariant::Default => {
                "hover:bg-sidebar-accent hover:text-sidebar-accent-foreground"
            }
            SidebarMenuButtonVariant::Outline => {
                "bg-background shadow-[0_0_0_1px_var(--sidebar-border)] hover:bg-sidebar-accent \
                 hover:text-sidebar-accent-foreground hover:shadow-[0_0_0_1px_var(--sidebar-accent)]"
            }
        },
        match size {
            SidebarMenuButtonSize::Default => "h-8 text-sm",
            SidebarMenuButtonSize::Sm => "h-7 text-xs",
            SidebarMenuButtonSize::Lg => {
                if state.icon() {
                    "h-12 text-sm p-0!"
                } else {
                    "h-12 text-sm"
                }
            }
        },
    ])
}

/// shadcn's `SidebarMenuAction`, beside a button of `size`, active or not.
pub(crate) fn menu_action_classes(
    show_on_hover: bool,
    size: SidebarMenuButtonSize,
    button_active: bool,
    state: State,
) -> SharedString {
    cn([
        "absolute top-1.5 right-1 flex aspect-square w-5 items-center justify-center rounded-md \
         p-0 text-sidebar-foreground ring-sidebar-ring outline-hidden transition-transform \
         hover:bg-sidebar-accent hover:text-sidebar-accent-foreground focus-visible:ring-2",
        match size {
            SidebarMenuButtonSize::Sm => "top-1",
            SidebarMenuButtonSize::Default => "top-1.5",
            SidebarMenuButtonSize::Lg => "top-2.5",
        },
        if state.icon() { "hidden" } else { "" },
        if show_on_hover {
            "opacity-0 group-focus-within/menu-item:opacity-100 group-hover/menu-item:opacity-100"
        } else {
            ""
        },
        if show_on_hover && button_active {
            "text-sidebar-accent-foreground"
        } else {
            ""
        },
    ])
}

/// shadcn's `SidebarMenuSub`.
pub(crate) fn menu_sub_classes(state: State) -> SharedString {
    cn([
        "mx-3.5 flex min-w-0 translate-x-px flex-col gap-1 border-l border-sidebar-border px-2.5 \
         py-0.5",
        if state.icon() { "hidden" } else { "" },
    ])
}

pub(crate) const MENU_SUB_ITEM: &str = "group/menu-sub-item relative";

/// shadcn's `SidebarMenuSubButton`.
pub(crate) fn menu_sub_button_classes(size: SidebarMenuSubButtonSize, active: bool, state: State) -> SharedString {
    cn([
        "flex h-7 min-w-0 -translate-x-px items-center gap-2 overflow-hidden rounded-md px-2 \
         text-sidebar-foreground ring-sidebar-ring outline-hidden hover:bg-sidebar-accent \
         hover:text-sidebar-accent-foreground focus-visible:ring-2 active:bg-sidebar-accent \
         active:text-sidebar-accent-foreground disabled:pointer-events-none disabled:opacity-50",
        if active {
            "bg-sidebar-accent text-sidebar-accent-foreground"
        } else {
            ""
        },
        match size {
            SidebarMenuSubButtonSize::Sm => "text-xs",
            SidebarMenuSubButtonSize::Md => "text-sm",
        },
        if state.icon() { "hidden" } else { "" },
    ])
}

/// The sub button's `[&>svg]:size-4 [&>svg]:shrink-0 [&>svg]:text-sidebar-accent-foreground`.
pub(crate) const MENU_SUB_ICON: &str = "size-4 shrink-0 text-sidebar-accent-foreground";

/// shadcn's `SidebarRail`.
pub(crate) fn rail_classes(state: State) -> SharedString {
    cn([
        "group/rail absolute inset-y-0 z-20 w-4 -translate-x-1/2 transition-all ease-linear flex",
        match state.side {
            SidebarSide::Left => "-right-4",
            SidebarSide::Right => "left-0",
        },
        match (state.side, state.open) {
            (SidebarSide::Left, true) | (SidebarSide::Right, false) => "cursor-w-resize",
            (SidebarSide::Left, false) | (SidebarSide::Right, true) => "cursor-e-resize",
        },
        if state.offcanvas() {
            "translate-x-0 hover:bg-sidebar"
        } else {
            ""
        },
        match (state.offcanvas(), state.side) {
            (true, SidebarSide::Left) => "-right-2",
            (true, SidebarSide::Right) => "-left-2",
            _ => "",
        },
    ])
}

/// The rail's `after:` line.
pub(crate) fn rail_line_classes(state: State) -> SharedString {
    cn([
        "absolute inset-y-0 left-1/2 w-[2px] group-hover/rail:bg-sidebar-border",
        if state.offcanvas() { "left-full" } else { "" },
    ])
}

/// The props of [`SidebarProvider`].
#[derive(Debug, Clone, PartialEq, Props)]
pub struct SidebarProviderProps {
    /// Open (expanded), held by the app; without it the provider keeps its
    /// own, from `defaultOpen`.
    pub open: Prop<Option<bool>>,
    /// Open at first (default true).
    #[prop(default = true)]
    pub default_open: Prop<bool>,
    /// The [`Sidebar`] and the [`SidebarInset`].
    pub children: Prop<Children>,
}

/// The events of [`SidebarProvider`].
#[derive(Debug, Clone, PartialEq, Event)]
pub enum SidebarProviderEvent {
    /// The sidebar opened or collapsed.
    #[args(open)]
    OpenChange(bool),
}

/// shadcn's SidebarProvider: the sidebar's state, and the row of the
/// sidebar and the content beside it. `mod+b` toggles it.
#[component]
pub fn SidebarProvider(props: SidebarProviderProps, cx: Scope<SidebarProviderEvent>) -> impl IntoElement {
    let own = signal(props.default_open.get_untracked());
    let open = computed(move || props.open.get().unwrap_or_else(|| own.get()));
    let set_open: Rc<dyn Fn(bool)> = Rc::new(move |next| {
        own.set(next);
        cx.emit(SidebarProviderEvent::OpenChange(next));
    });
    let ctx = SidebarContext {
        open,
        set_open,
        side: signal(SidebarSide::Left),
        variant: signal(SidebarVariant::Sidebar),
        collapsible: signal(SidebarCollapsible::Offcanvas),
    };
    provide_context(ctx.clone());
    let keys = ctx.clone();
    on_key("mod+b", move |_| keys.toggle());
    let ctx = Some(ctx);
    view()
        .app_class(move || Some(wrapper_classes(state(&ctx))))
        .child(props.children)
}

/// The props of [`Sidebar`].
#[derive(Debug, Clone, PartialEq, Props)]
pub struct SidebarProps {
    /// `left` (the default) or `right`.
    #[prop(default)]
    pub side: Prop<SidebarSide>,
    /// `sidebar` (the default), `floating` or `inset`.
    #[prop(default)]
    pub variant: Prop<SidebarVariant>,
    /// `offcanvas` (the default), `icon` or `none`.
    #[prop(default)]
    pub collapsible: Prop<SidebarCollapsible>,
    /// Its header, content and footer.
    pub children: Prop<Children>,
}

/// shadcn's Sidebar: the panel at the edge of its [`SidebarProvider`].
#[component]
pub fn Sidebar(props: SidebarProps, _cx: Scope<NoEvent>) -> impl IntoElement {
    let ctx = SidebarContext::find();
    if let Some(c) = &ctx {
        let c = c.clone();
        effect(move || {
            c.side.set(props.side.get());
            c.variant.set(props.variant.get());
            c.collapsible.set(props.collapsible.get());
        });
    }
    if props.collapsible.get_untracked() == SidebarCollapsible::None {
        return view()
            .app_class(Some(SharedString::from(STATIC)))
            .child(props.children)
            .into_element();
    }
    let (a, b, c) = (ctx.clone(), ctx.clone(), ctx);
    view()
        .app_class(Some(SharedString::from(OUTER)))
        .child(view().app_class(move || Some(gap_classes(state(&a)))))
        .child(
            view().app_class(move || Some(container_classes(state(&b)))).child(
                view()
                    .app_class(move || Some(inner_classes(state(&c))))
                    .child(props.children),
            ),
        )
        .into_element()
}

/// The props of the sidebar's plain parts.
#[derive(Debug, Clone, PartialEq, Props)]
pub struct SidebarPartProps {
    /// The content.
    pub children: Prop<Children>,
}

/// shadcn's SidebarHeader: the top of the sidebar.
#[component]
pub fn SidebarHeader(props: SidebarPartProps, _cx: Scope<NoEvent>) -> impl IntoElement {
    view().app_class(Some(SharedString::from(HEADER))).child(props.children)
}

/// shadcn's SidebarFooter: the bottom of the sidebar.
#[component]
pub fn SidebarFooter(props: SidebarPartProps, _cx: Scope<NoEvent>) -> impl IntoElement {
    view().app_class(Some(SharedString::from(FOOTER))).child(props.children)
}

/// shadcn's SidebarContent: the groups between the header and the footer,
/// which scroll (`overflow-auto`).
#[component]
pub fn SidebarContent(props: SidebarPartProps, _cx: Scope<NoEvent>) -> impl IntoElement {
    let ctx = SidebarContext::find();
    scroll()
        .scrollbar(false)
        .app_class(move || Some(content_classes(state(&ctx))))
        .child(props.children)
}

/// shadcn's SidebarGroup: a section of the sidebar.
#[component]
pub fn SidebarGroup(props: SidebarPartProps, _cx: Scope<NoEvent>) -> impl IntoElement {
    view().app_class(Some(SharedString::from(GROUP))).child(props.children)
}

/// The props of [`SidebarGroupLabel`].
#[derive(Debug, Clone, PartialEq, Props)]
pub struct SidebarGroupLabelProps {
    /// Its text.
    #[prop(default)]
    pub label: Prop<SharedString>,
}

/// shadcn's SidebarGroupLabel: a group's title, hidden while collapsed to
/// icons.
#[component]
pub fn SidebarGroupLabel(props: SidebarGroupLabelProps, _cx: Scope<NoEvent>) -> impl IntoElement {
    let ctx = SidebarContext::find();
    view()
        .app_class(move || Some(group_label_classes(state(&ctx))))
        .child(text(move || props.label.get()))
}

/// shadcn's SidebarGroupContent: a group's menu.
#[component]
pub fn SidebarGroupContent(props: SidebarPartProps, _cx: Scope<NoEvent>) -> impl IntoElement {
    view().app_class(Some(SharedString::from(GROUP_CONTENT))).child(props.children)
}

/// shadcn's SidebarMenu: a list of items.
#[component]
pub fn SidebarMenu(props: SidebarPartProps, _cx: Scope<NoEvent>) -> impl IntoElement {
    view()
        .role(AccessibilityRole::List)
        .app_class(Some(SharedString::from(MENU)))
        .child(props.children)
}

/// shadcn's SidebarMenuItem: an item of a [`SidebarMenu`].
#[component]
pub fn SidebarMenuItem(props: SidebarPartProps, _cx: Scope<NoEvent>) -> impl IntoElement {
    provide_context(MenuItemContext {
        actions: signal(0),
        size: signal(SidebarMenuButtonSize::Default),
        active: signal(false),
    });
    view().app_class(Some(SharedString::from(MENU_ITEM))).child(props.children)
}

/// The props of [`SidebarMenuButton`].
#[derive(Debug, Clone, PartialEq, Props)]
pub struct SidebarMenuButtonProps {
    /// Its text.
    pub label: Prop<Option<SharedString>>,
    /// A Lucide icon before the text (all that shows while collapsed to
    /// icons).
    pub icon: Prop<Option<IconName>>,
    /// The page it leads to is the one shown (`isActive`).
    #[prop(default)]
    pub is_active: Prop<bool>,
    /// `default` or `outline`.
    #[prop(default)]
    pub variant: Prop<SidebarMenuButtonVariant>,
    /// `default`, `sm` or `lg`.
    #[prop(default)]
    pub size: Prop<SidebarMenuButtonSize>,
    /// No presses, half opacity.
    #[prop(default)]
    pub disabled: Prop<bool>,
    /// Laid in another component's trigger (shadcn's
    /// `<CollapsibleTrigger asChild>` or `<DropdownMenuTrigger asChild>`
    /// around it): it takes no presses and is no button for screen readers,
    /// so the trigger around it gets them. Read once, when it is made.
    #[prop(default)]
    pub in_trigger: Prop<bool>,
    /// Content after the label.
    pub children: Prop<Children>,
}

/// The events of [`SidebarMenuButton`].
#[derive(Debug, Clone, PartialEq, Event)]
pub enum SidebarMenuButtonEvent {
    /// It was pressed.
    Press,
}

/// shadcn's SidebarMenuButton: an item's button, its icon and label.
#[component]
pub fn SidebarMenuButton(props: SidebarMenuButtonProps, cx: Scope<SidebarMenuButtonEvent>) -> impl IntoElement {
    let ctx = SidebarContext::find();
    let item = use_context::<MenuItemContext>();
    if let Some(item) = item {
        effect(move || {
            item.size.set(props.size.get());
            item.active.set(props.is_active.get());
        });
    }
    let label = props.label;
    let button = view()
        .cursor_pointer()
        .disabled(props.disabled)
        .app_class(move || {
            Some(menu_button_classes(
                props.variant.get(),
                props.size.get(),
                props.is_active.get(),
                item.is_some_and(|i| i.actions.get() > 0),
                state(&ctx),
            ))
        });
    let button = if props.in_trigger.get_untracked() {
        button
    } else {
        button
            .role(AccessibilityRole::Button)
            .accessibility_state(move || nsh_core::AccessibilityState {
                selected: props.is_active.get(),
                ..Default::default()
            })
            .label(move || label.get().unwrap_or_default())
            .on_press(move || cx.emit(SidebarMenuButtonEvent::Press))
    };
    button
        .child(dynamic(move || {
            props.icon.get().map(|name| {
                icon(name)
                    .app_class(Some(SharedString::from("size-4 shrink-0")))
                    .into_element()
            })
        }))
        .child(dynamic(move || {
            label.get().map(|label| {
                text(label)
                    .app_class(Some(SharedString::from("min-w-0 shrink truncate")))
                    .into_element()
            })
        }))
        .child(props.children)
}

/// shadcn's SidebarSeparator: a line between the sidebar's parts.
#[component]
pub fn SidebarSeparator(_props: SidebarPartProps, _cx: Scope<NoEvent>) -> impl IntoElement {
    view()
        .accessibility_elements_hidden(true)
        .app_class(Some(SharedString::from(SEPARATOR)))
}

/// The props of [`SidebarTrigger`].
#[derive(Debug, Clone, PartialEq, Props)]
pub struct SidebarTriggerProps {
    /// What screen readers say (shadcn's `sr-only` text).
    pub accessibility_label: Prop<Option<SharedString>>,
}

/// shadcn's SidebarTrigger: a ghost icon button that opens and collapses
/// the sidebar.
#[component]
pub fn SidebarTrigger(props: SidebarTriggerProps, _cx: Scope<NoEvent>) -> impl IntoElement {
    let ctx = SidebarContext::find();
    crate::ui::button::button()
        .variant(ButtonVariant::Ghost)
        .size(ButtonSize::Icon)
        .icon(Some(IconName::PanelLeft))
        .accessibility_label(move || {
            props
                .accessibility_label
                .get()
                .or_else(|| Some("Toggle Sidebar".into()))
        })
        .app_class(Some(SharedString::from("size-7")))
        .on_press(move || {
            if let Some(ctx) = &ctx {
                ctx.toggle();
            }
        })
}

/// The props of [`SidebarMenuAction`].
#[derive(Debug, Clone, PartialEq, Props)]
pub struct SidebarMenuActionProps {
    /// Hidden until the pointer is over its item or the item has the
    /// keyboard focus (`showOnHover`).
    #[prop(default)]
    pub show_on_hover: Prop<bool>,
    /// A Lucide icon.
    pub icon: Prop<Option<IconName>>,
    /// What screen readers say (shadcn's `sr-only` text).
    pub accessibility_label: Prop<Option<SharedString>>,
    /// Content after the icon: a menu whose trigger is the icon.
    pub children: Prop<Children>,
}

/// The events of [`SidebarMenuAction`].
#[derive(Debug, Clone, PartialEq, Event)]
pub enum SidebarMenuActionEvent {
    /// It was pressed.
    Press,
}

/// shadcn's SidebarMenuAction: a small button at the end of an item's
/// button, hidden while the sidebar is collapsed to icons.
#[component]
pub fn SidebarMenuAction(props: SidebarMenuActionProps, cx: Scope<SidebarMenuActionEvent>) -> impl IntoElement {
    let ctx = SidebarContext::find();
    let item = use_context::<MenuItemContext>();
    if let Some(item) = item {
        item.actions.update(|n| *n += 1);
        cleanup(move || item.actions.update(|n| *n = n.saturating_sub(1)));
    }
    view()
        .role(AccessibilityRole::Button)
        .cursor_pointer()
        .label(move || props.accessibility_label.get().unwrap_or_default())
        .on_press(move || cx.emit(SidebarMenuActionEvent::Press))
        .app_class(move || {
            Some(menu_action_classes(
                props.show_on_hover.get(),
                item.map_or(SidebarMenuButtonSize::Default, |i| i.size.get()),
                item.is_some_and(|i| i.active.get()),
                state(&ctx),
            ))
        })
        .child(dynamic(move || {
            props.icon.get().map(|name| {
                icon(name)
                    .app_class(Some(SharedString::from("size-4 shrink-0")))
                    .into_element()
            })
        }))
        .child(props.children)
}

/// shadcn's SidebarMenuSub: the items under an item, hidden while the
/// sidebar is collapsed to icons.
#[component]
pub fn SidebarMenuSub(props: SidebarPartProps, _cx: Scope<NoEvent>) -> impl IntoElement {
    let ctx = SidebarContext::find();
    view()
        .role(AccessibilityRole::List)
        .app_class(move || Some(menu_sub_classes(state(&ctx))))
        .child(props.children)
}

/// shadcn's SidebarMenuSubItem: an item of a [`SidebarMenuSub`].
#[component]
pub fn SidebarMenuSubItem(props: SidebarPartProps, _cx: Scope<NoEvent>) -> impl IntoElement {
    view().app_class(Some(SharedString::from(MENU_SUB_ITEM))).child(props.children)
}

/// The props of [`SidebarMenuSubButton`].
#[derive(Debug, Clone, PartialEq, Props)]
pub struct SidebarMenuSubButtonProps {
    /// Its text.
    pub label: Prop<Option<SharedString>>,
    /// A Lucide icon before the text.
    pub icon: Prop<Option<IconName>>,
    /// `sm` or `md` (the default).
    #[prop(default)]
    pub size: Prop<SidebarMenuSubButtonSize>,
    /// The page it leads to is the one shown (`isActive`).
    #[prop(default)]
    pub is_active: Prop<bool>,
    /// No presses, half opacity.
    #[prop(default)]
    pub disabled: Prop<bool>,
    /// Content after the label.
    pub children: Prop<Children>,
}

/// The events of [`SidebarMenuSubButton`].
#[derive(Debug, Clone, PartialEq, Event)]
pub enum SidebarMenuSubButtonEvent {
    /// It was pressed.
    Press,
}

/// shadcn's SidebarMenuSubButton: a link of a [`SidebarMenuSubItem`].
#[component]
pub fn SidebarMenuSubButton(
    props: SidebarMenuSubButtonProps,
    cx: Scope<SidebarMenuSubButtonEvent>,
) -> impl IntoElement {
    let ctx = SidebarContext::find();
    let label = props.label;
    view()
        .role(AccessibilityRole::Link)
        .cursor_pointer()
        .disabled(props.disabled)
        .accessibility_state(move || nsh_core::AccessibilityState {
            selected: props.is_active.get(),
            ..Default::default()
        })
        .label(move || label.get().unwrap_or_default())
        .on_press(move || cx.emit(SidebarMenuSubButtonEvent::Press))
        .app_class(move || {
            Some(menu_sub_button_classes(
                props.size.get(),
                props.is_active.get(),
                state(&ctx),
            ))
        })
        .child(dynamic(move || {
            props.icon.get().map(|name| {
                icon(name)
                    .app_class(Some(SharedString::from(MENU_SUB_ICON)))
                    .into_element()
            })
        }))
        .child(dynamic(move || {
            label.get().map(|label| {
                text(label)
                    .app_class(Some(SharedString::from("min-w-0 shrink truncate")))
                    .into_element()
            })
        }))
        .child(props.children)
}

/// shadcn's SidebarRail: a thin strip along the sidebar's inner edge that
/// opens and collapses it, its line shown under the pointer.
#[component]
pub fn SidebarRail(_props: SidebarPartProps, _cx: Scope<NoEvent>) -> impl IntoElement {
    let ctx = SidebarContext::find();
    let (a, b, c) = (ctx.clone(), ctx.clone(), ctx);
    view()
        .role(AccessibilityRole::Button)
        .label("Toggle Sidebar")
        .on_press(move || {
            if let Some(ctx) = &a {
                ctx.toggle();
            }
        })
        .app_class(move || Some(rail_classes(state(&b))))
        .child(view().app_class(move || Some(rail_line_classes(state(&c)))))
}

/// shadcn's SidebarInset: the content beside an `inset` sidebar (the page
/// beside any other).
#[component]
pub fn SidebarInset(props: SidebarPartProps, _cx: Scope<NoEvent>) -> impl IntoElement {
    let ctx = SidebarContext::find();
    view()
        .app_class(move || Some(inset_classes(state(&ctx))))
        .child(props.children)
}

pub(crate) fn register(registry: &mut Registry) {
    registry
        .register::<SidebarProvider>()
        .register::<Sidebar>()
        .register::<SidebarHeader>()
        .register::<SidebarFooter>()
        .register::<SidebarContent>()
        .register::<SidebarGroup>()
        .register::<SidebarGroupLabel>()
        .register::<SidebarGroupContent>()
        .register::<SidebarMenu>()
        .register::<SidebarMenuItem>()
        .register::<SidebarMenuButton>()
        .register::<SidebarMenuAction>()
        .register::<SidebarMenuSub>()
        .register::<SidebarMenuSubItem>()
        .register::<SidebarMenuSubButton>()
        .register::<SidebarSeparator>()
        .register::<SidebarTrigger>()
        .register::<SidebarRail>()
        .register::<SidebarInset>();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_class_is_known_to_nsh() {
        let mut all: Vec<SharedString> =
            [STATIC, OUTER, HEADER, FOOTER, SEPARATOR, GROUP, GROUP_CONTENT, MENU, MENU_ITEM, MENU_SUB_ITEM, MENU_SUB_ICON, "size-4 shrink-0 min-w-0 shrink truncate size-7"]
                .into_iter()
                .map(SharedString::from)
                .collect();
        for open in [true, false] {
            for side in [SidebarSide::Left, SidebarSide::Right] {
                for variant in [SidebarVariant::Sidebar, SidebarVariant::Floating, SidebarVariant::Inset] {
                    for collapsible in [
                        SidebarCollapsible::Offcanvas,
                        SidebarCollapsible::Icon,
                        SidebarCollapsible::None,
                    ] {
                        let s = State { open, side, variant, collapsible };
                        all.extend([
                            wrapper_classes(s),
                            gap_classes(s),
                            container_classes(s),
                            inner_classes(s),
                            inset_classes(s),
                            content_classes(s),
                            group_label_classes(s),
                            menu_sub_classes(s),
                            rail_classes(s),
                            rail_line_classes(s),
                        ]);
                        for size in [SidebarMenuSubButtonSize::Sm, SidebarMenuSubButtonSize::Md] {
                            for active in [false, true] {
                                all.push(menu_sub_button_classes(size, active, s));
                            }
                        }
                        for v in [SidebarMenuButtonVariant::Default, SidebarMenuButtonVariant::Outline] {
                            for size in [
                                SidebarMenuButtonSize::Default,
                                SidebarMenuButtonSize::Sm,
                                SidebarMenuButtonSize::Lg,
                            ] {
                                for active in [false, true] {
                                    for has_action in [false, true] {
                                        all.push(menu_button_classes(v, size, active, has_action, s));
                                    }
                                    for show_on_hover in [false, true] {
                                        all.push(menu_action_classes(show_on_hover, size, active, s));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        let mut unknown: Vec<String> = all.iter().flat_map(|c| crate::cn::unknown_classes(c)).collect();
        unknown.dedup();
        assert!(unknown.is_empty(), "classes NSH does not know: {unknown:?}");
    }

    /// An action in the item makes room for itself (`pr-8`), which the
    /// collapsed sidebar's `p-2!` overrides; the action and the sub-menu
    /// hide while collapsed to icons; the action sits by the button's size.
    #[test]
    fn parts_follow_the_item_and_the_sidebar() {
        let open = State { open: true, collapsible: SidebarCollapsible::Icon, ..State::default() };
        let icons = State { open: false, ..open };
        let (v, size) = (SidebarMenuButtonVariant::Default, SidebarMenuButtonSize::Default);
        assert!(menu_button_classes(v, size, false, true, open).contains(" pr-8"));
        assert!(!menu_button_classes(v, size, false, false, open).contains("pr-8"));
        let collapsed = menu_button_classes(v, size, false, true, icons);
        assert!(collapsed.find("pr-8") < collapsed.find("p-2!"));
        assert!(menu_action_classes(true, size, false, icons).ends_with("hidden opacity-0 group-focus-within/menu-item:opacity-100 group-hover/menu-item:opacity-100"));
        assert!(menu_action_classes(false, SidebarMenuButtonSize::Lg, false, open).contains("top-2.5"));
        assert!(menu_sub_classes(icons).ends_with("hidden"));
        assert!(!menu_sub_classes(open).contains("hidden"));
        assert!(menu_sub_button_classes(SidebarMenuSubButtonSize::Md, false, icons).ends_with("hidden"));
    }
}
