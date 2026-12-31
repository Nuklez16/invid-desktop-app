//! Components from 1.0.0's `src/components` and `base.css`, one per file.
//! Screens build on these and on `theme`; see docs/native/ui.md.
pub mod alert;
pub mod avatar;
pub mod badge;
pub mod button;
pub mod checkbox;
pub mod chips;
pub mod confirm;
pub mod context_menu;
pub mod copy_button;
pub mod cover;
pub mod dialog;
pub mod edge;
pub mod empty;
pub mod focus;
pub mod history;
pub mod icon;
pub mod icon_button;
pub mod images;
pub mod jump_pill;
pub mod label;
pub mod layers;
pub mod lightbox;
pub mod link;
pub mod pending_media;
pub mod popover;
pub mod profile_card;
pub mod scrollbar;
pub mod segmented;
pub mod select;
pub mod selectable;
pub mod slider;
pub mod spinner;
pub mod status_line;
pub mod switch;
pub mod tag;
pub mod text_field;
pub mod toast;
pub mod tooltip;
pub mod video_player;
pub mod voice_note;

pub use alert::Alert;
pub use avatar::{Avatar, Presence};
pub use badge::{Count, RailBadge, ToolBadge};
pub use button::{Button, ButtonSize, ButtonVariant};
pub use checkbox::Checkbox;
pub use chips::{Chip, chips_box};
pub use confirm::{Confirm, ConfirmDialog};
pub use copy_button::CopyButton;
pub use dialog::Dialog;
pub use empty::EmptyState;
pub use focus::Keyboard;
pub use icon::Icon;
pub use icon_button::{IconButton, IconButtonSize};
pub use jump_pill::JumpPill;
pub use label::{Spaced, display_title, overline};
pub use layers::Layer;
pub use lightbox::Lightbox;
pub use link::Link;
pub use pending_media::{PendingStatus, PendingTile};
pub use popover::{MenuRow, Popover, menu_rule, popover_surface};
pub use scrollbar::Scrollbar;
pub use segmented::Segmented;
pub use select::Select;
pub use selectable::{InlinePicture, Names, PICTURE_ROOM, Selection, selectable};
pub use slider::Slider;
pub use spinner::{Busy, Spinner};
pub use status_line::StatusLine;
pub use switch::Switch;
pub use tag::Tag;
pub use text_field::{FieldChrome, FieldEvent, FieldKey, FieldStyle, TextField};
pub use toast::Toast;
pub use tooltip::tooltip;
pub use video_player::{InlineVideo, VideoPlayer};

use gpui::App;

/// Fonts, key bindings and the shared overlay state. Call once at start-up.
/// A callback that needs only the window and app, such as a menu action.
pub type Handler = std::rc::Rc<dyn Fn(&mut gpui::Window, &mut gpui::App)>;

pub fn init(cx: &mut App) {
    if let Err(error) = crate::assets::load_fonts(cx) {
        eprintln!("Invid could not load its fonts: {error}");
    }
    text_field::bind_keys(cx);
    // 1.0.0's text was antialiased in grey, without colour fringes.
    cx.set_text_rendering_mode(gpui::TextRenderingMode::Grayscale);
}
