//! Colours of Outlook on the web. Measured in its dark theme on 2026-12-16; the light values are
//! the Fluent 2 tokens of the same roles. High contrast keeps the app's own palette.

use gpui_kit::Hsla;

use crate::theme::{self, Shade, color};
use app_base::format;

pub(super) struct Skin {
    /// Behind the panels and under the folder list.
    pub canvas: Hsla,
    /// Command bar, message rows and the open mail's card.
    pub panel: Hsla,
    pub stroke: Hsla,
    pub card_stroke: Hsla,
    pub hover: Hsla,
    pub folder_selected: Hsla,
    pub message_selected: Hsla,
    pub text: Hsla,
    pub text_soft: Hsla,
    pub text_muted: Hsla,
    pub text_disabled: Hsla,
    /// Unread bar, unread subject and time.
    pub brand: Hsla,
    pub count: Hsla,
    pub button: Hsla,
    pub button_hover: Hsla,
    pub on_button: Hsla,
    /// Command icons. Outlook gives each kind its own colour.
    pub icon_neutral: Hsla,
    pub icon_green: Hsla,
    pub icon_blue: Hsla,
    pub icon_purple: Hsla,
    pub icon_red: Hsla,
}

pub(super) fn skin() -> Skin {
    match theme::shade() {
        Shade::Dark => Skin {
            canvas: color(0x141414),
            panel: color(0x292929),
            stroke: color(0x525252),
            card_stroke: color(0x1f1f1f),
            hover: color(0x383838),
            folder_selected: color(0x333333),
            message_selected: color(0x0a2e4a),
            text: color(0xffffff),
            text_soft: color(0xd6d6d6),
            text_muted: color(0xadadad),
            text_disabled: color(0x5c5c5c),
            brand: color(0x479ef5),
            count: color(0x77b7f7),
            button: color(0x115ea3),
            button_hover: color(0x0f6cbd),
            on_button: color(0xffffff),
            icon_neutral: color(0xbdbdbd),
            icon_green: color(0x6ba02b),
            icon_blue: color(0x3595de),
            icon_purple: color(0xbb68c6),
            icon_red: color(0xdc5f63),
        },
        Shade::Light => Skin {
            canvas: color(0xf5f5f5),
            panel: color(0xffffff),
            stroke: color(0xe0e0e0),
            card_stroke: color(0xf0f0f0),
            hover: color(0xf5f5f5),
            folder_selected: color(0xe0e0e0),
            message_selected: color(0xcfe4fa),
            text: color(0x242424),
            text_soft: color(0x424242),
            text_muted: color(0x616161),
            text_disabled: color(0xbdbdbd),
            brand: color(0x0f6cbd),
            count: color(0x115ea3),
            button: color(0x0f6cbd),
            button_hover: color(0x115ea3),
            on_button: color(0xffffff),
            icon_neutral: color(0x424242),
            icon_green: color(0x498205),
            icon_blue: color(0x0f6cbd),
            icon_purple: color(0xb146c2),
            icon_red: color(0xd13438),
        },
        Shade::HighContrast => Skin {
            canvas: theme::background(),
            panel: theme::surface(),
            stroke: theme::border_strong(),
            card_stroke: theme::border_strong(),
            hover: theme::row_hover(),
            folder_selected: theme::surface_raised(),
            message_selected: theme::surface_raised(),
            text: theme::text(),
            text_soft: theme::text_soft(),
            text_muted: theme::text_muted(),
            text_disabled: theme::text_faint(),
            brand: theme::accent_text(),
            count: theme::accent_text(),
            button: theme::accent(),
            button_hover: theme::accent(),
            on_button: theme::on_accent(),
            icon_neutral: theme::text(),
            icon_green: theme::text(),
            icon_blue: theme::text(),
            icon_purple: theme::text(),
            icon_red: theme::text(),
        },
    }
}

/// Dark and pale tone of each initials circle. The dark theme fills with the dark one, the light
/// theme with the pale one.
const AVATAR_TONES: [(u32, u32); 8] = [
    (0x202427, 0xbcc3c7),
    (0x50301a, 0xddc3b0),
    (0x6b0043, 0xeca5d1),
    (0x8f4e00, 0xffddb3),
    (0x3f3682, 0xd2ccf8),
    (0x5a003b, 0xd696c0),
    (0x80215d, 0xf7c0e3),
    (0x004377, 0xa9d3f2),
];

/// Fill and text colour of the initials circle for `key`.
pub(super) fn avatar_colors(key: &str) -> (Hsla, Hsla) {
    let (dark, pale) = AVATAR_TONES[app_ui_kit::theme::palette_index(key) % AVATAR_TONES.len()];
    if theme::shade() == Shade::Light {
        (color(pale), color(dark))
    } else {
        (color(dark), color(pale))
    }
}
