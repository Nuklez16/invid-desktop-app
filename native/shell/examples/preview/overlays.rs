//! Overlay states, each drawn over the gallery.
use crate::gallery::Gallery;
use gpui::{
    AnyView, App, AppContext, Context, Entity, IntoElement, Render, Window, div, img, point,
    prelude::*, px,
};
use invid_shell::{
    assets, theme,
    ui::{
        Confirm, ConfirmDialog, Lightbox,
        context_menu::{self, Item},
        toast::{self, Toast},
    },
};

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Dialog,
    Lightbox,
    Plain,
}

struct Over {
    gallery: Entity<Gallery>,
    kind: Kind,
    open: bool,
}

impl Render for Over {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let me = cx.entity();
        let close = move |_: &mut Window, cx: &mut App| {
            me.update(cx, |o, cx| {
                o.open = false;
                cx.notify();
            })
        };
        div()
            .size_full()
            .child(self.gallery.clone())
            .when(self.open && self.kind == Kind::Dialog, |d| {
                d.child(ConfirmDialog::new(
                    "confirm",
                    Confirm::delete_message(),
                    close.clone(),
                    close.clone(),
                ))
            })
            .when(self.open && self.kind == Kind::Lightbox, |d| {
                d.child(Lightbox::new(
                    "viewer",
                    img(assets::DEFAULT_AVATAR)
                        .size(px(480.))
                        .rounded(theme::RADIUS_PANEL)
                        .shadow(theme::shadow_dialog()),
                    close.clone(),
                ))
            })
    }
}

fn over(kind: Kind, window: &mut Window, cx: &mut App) -> Entity<Over> {
    let gallery = cx.new(|cx| Gallery::new(window, cx));
    cx.new(|_| Over {
        gallery,
        kind,
        open: true,
    })
}

pub fn dialog(window: &mut Window, cx: &mut App) -> AnyView {
    over(Kind::Dialog, window, cx).into()
}

pub fn lightbox(window: &mut Window, cx: &mut App) -> AnyView {
    over(Kind::Lightbox, window, cx).into()
}

pub fn menu(window: &mut Window, cx: &mut App) -> AnyView {
    window.on_next_frame(|window, cx| {
        context_menu::open(
            point(px(420.), px(260.)),
            vec![
                Item::reactions(
                    vec!["\u{1f44d}".into(), "\u{1f525}".into(), "\u{1f480}".into()],
                    |_, _, _| {},
                ),
                Item::action("Reply", |_, _| {}).icon("reply"),
                Item::action("Copy text", |_, _| {})
                    .icon("content_copy")
                    .hint("Ctrl+C"),
                Item::action("Edit", |_, _| {}).icon("edit").disabled(true),
                Item::Separator,
                Item::action("Delete message", |_, _| {})
                    .icon("delete")
                    .danger(true),
            ],
            window,
            cx,
        );
    });
    over(Kind::Plain, window, cx).into()
}

pub fn toast(window: &mut Window, cx: &mut App) -> AnyView {
    toast::show(
        Toast::done("Photo saved", "Saved to Pictures/Invid.").action("Show in folder", |_, _| {}),
        cx,
    );
    over(Kind::Plain, window, cx).into()
}
