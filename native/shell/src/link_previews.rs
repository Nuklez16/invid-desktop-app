//! The Link previews setting (docs/user/link-previews.md): on unless turned
//! off, kept in the profile, and shown in Settings' Messages tab. Off means
//! no card is fetched, none is sent and none is shown.
//!
//! The Messages tab is the direct messages' own while signed in to
//! Invid.au; signed out, it holds only this switch, Check spelling and Show
//! formatting as you type, the ones that voice channel chat uses.
use crate::screens::settings;
use crate::ui::Switch;
use gpui::{AnyElement, App, Global, IntoElement, ParentElement, Styled};
use invid_core::migration::NativeProfile;
use std::{rc::Rc, sync::Arc};

/// The choice, and where it is saved.
pub struct LinkPreviews {
    on: bool,
    profile: Option<Arc<NativeProfile>>,
}

impl Global for LinkPreviews {}

/// Reads the choice from the profile, once, and offers the switch while
/// no other Messages tab does.
pub fn install(profile: Arc<NativeProfile>, cx: &mut App) {
    let on = profile.link_previews();
    cx.set_global(LinkPreviews {
        on,
        profile: Some(profile),
    });
    if !settings::shown(cx).iter().any(|(id, ..)| *id == "messages") {
        register_tab(cx);
    }
}

/// Whether link previews are made, sent and shown.
pub fn enabled(cx: &App) -> bool {
    cx.try_global::<LinkPreviews>().is_none_or(|l| l.on)
}

/// Turns previews on or off and saves the choice.
pub fn set(on: bool, cx: &mut App) {
    let profile = cx
        .try_global::<LinkPreviews>()
        .and_then(|l| l.profile.clone());
    if let Some(profile) = &profile
        && let Err(error) = profile.save_link_previews(on)
    {
        crate::ui::toast::show(
            crate::ui::Toast::danger(
                "Couldn't save the setting",
                crate::debug::io_error(
                    cx,
                    "Unlock your keyring and try again.",
                    "NativeProfile::save_link_previews",
                    &error,
                ),
            ),
            cx,
        );
        return;
    }
    cx.set_global(LinkPreviews { on, profile });
    cx.refresh_windows();
}

/// The settings group with the switch.
pub fn group(cx: &App) -> AnyElement {
    settings::group(
        "Links",
        [Switch::new("pref-link-previews", enabled(cx), "Link previews")
            .hint(
                "When you send a link, your app fetches its title and picture and sends them with the message. Turn off to send links without previews and hide previews from others.",
            )
            .on_change(|on, _, cx| set(on, cx))
            .into_any_element()],
    )
}

/// The Messages tab with only what voice channel chat uses, for while
/// nobody is signed in to Invid.au.
pub fn register_tab(cx: &mut App) {
    let panel: settings::Panel = Rc::new(|_, cx| {
        gpui::div()
            .flex()
            .flex_col()
            .w_full()
            .gap(crate::theme::sp(24.))
            .child(crate::spelling::group(cx))
            .child(group(cx))
            .into_any_element()
    });
    settings::register("messages", panel, cx);
}
