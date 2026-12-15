//! A card's coloured top border (`border-top: 3px solid` over a rounded
//! card in 1.0.0). GPUI gives an element one border colour, so the top is
//! drawn as its own layer over the card; a border on one side follows the
//! card's corner radius as CSS does, tapering into the sides.
use crate::theme;
use gpui::{Div, Rgba, Styled, div};

/// Put this last in a `relative()` card with `RADIUS_PANEL` corners.
pub fn top_edge(colour: Rgba) -> Div {
    div()
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .bottom_0()
        .rounded(theme::RADIUS_PANEL)
        .border_t(theme::sp(3.))
        .border_color(colour)
}
