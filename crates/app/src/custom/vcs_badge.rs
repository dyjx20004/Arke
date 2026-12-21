//! TortoiseOverlays corner badge renderer overlaid on item icons.

use arke_custom_vcs::VcsStatus;
use gpui::{AnyElement, Div, Pixels, Rgba, div, prelude::*, svg};

use crate::assets::Icon;
use crate::theme;

/// Draws `visual` with a TortoiseOverlays status badge in its bottom-left corner.
pub(crate) fn with_vcs_badge(visual: AnyElement, status: VcsStatus, icon: Pixels) -> AnyElement {
    div()
        .relative()
        .flex_none()
        .child(visual)
        .child(badge_overlay(status, icon))
        .into_any_element()
}

fn badge_overlay(status: VcsStatus, icon: Pixels) -> Div {
    let size = (icon * 0.56)
        .max(theme::scaled_px(10.))
        .min(theme::scaled_px(24.));
    let ring = size + theme::scaled_px(2.);
    let offset = -(size * 0.14);
    let ring_offset = offset - theme::scaled_px(1.);
    let (plate, plate_color, glyph, glyph_color) = look(status);

    let layer = |path: Icon, color: Rgba, side: Pixels, at: Pixels| {
        svg()
            .absolute()
            .left(at)
            .bottom(at)
            .size(side)
            .path(path.path())
            .text_color(color)
    };

    div()
        .absolute()
        .left(ring_offset)
        .bottom(ring_offset)
        .size(ring)
        .child(layer(plate, theme::vcs_ring(), ring, gpui::px(0.)))
        .child(layer(plate, plate_color, size, theme::scaled_px(1.)))
        .child(layer(glyph, glyph_color, size, theme::scaled_px(1.)))
}

fn look(status: VcsStatus) -> (Icon, Rgba, Icon, Rgba) {
    match status {
        VcsStatus::Normal => (
            Icon::VcsBadgeCircle,
            theme::vcs_normal(),
            Icon::VcsGlyphCheck,
            theme::vcs_glyph(),
        ),
        VcsStatus::Modified => (
            Icon::VcsBadgeCircle,
            theme::vcs_modified(),
            Icon::VcsGlyphBang,
            theme::vcs_glyph(),
        ),
        VcsStatus::Conflict => (
            Icon::VcsBadgeTriangle,
            theme::vcs_conflict(),
            Icon::VcsGlyphBang,
            theme::vcs_conflict_glyph(),
        ),
        VcsStatus::Unversioned => (
            Icon::VcsBadgeCircle,
            theme::vcs_unversioned(),
            Icon::VcsGlyphQuestion,
            theme::vcs_glyph(),
        ),
        VcsStatus::Added => (
            Icon::VcsBadgeCircle,
            theme::vcs_added(),
            Icon::VcsGlyphPlus,
            theme::vcs_glyph(),
        ),
        VcsStatus::Deleted => (
            Icon::VcsBadgeCircle,
            theme::vcs_deleted(),
            Icon::VcsGlyphCross,
            theme::vcs_glyph(),
        ),
        VcsStatus::Locked => (
            Icon::VcsBadgeCircle,
            theme::vcs_locked(),
            Icon::VcsGlyphLock,
            theme::vcs_glyph(),
        ),
        VcsStatus::Ignored => (
            Icon::VcsBadgeCircle,
            theme::vcs_ignored(),
            Icon::VcsGlyphMinus,
            theme::vcs_glyph(),
        ),
        VcsStatus::ReadOnly => (
            Icon::VcsBadgeCircle,
            theme::vcs_readonly(),
            Icon::VcsGlyphCheck,
            theme::vcs_glyph(),
        ),
    }
}
