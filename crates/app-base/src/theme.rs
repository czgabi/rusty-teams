use std::borrow::Cow;

use gpui_kit::component::elevation::{self, Elevation, ElevationTokens};
use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::*;

mod custom;
mod presets;
mod scale;
mod schemes;

pub use custom::{
    CONTRAST_MAX, CONTRAST_MIN, ColorField, ColorGroup, Customization, MIN_TEXT_CONTRAST,
    ShadeOverrides, contrast_ratio, format_hex, parse_hex, resolve as resolve_palette,
    text_contrast,
};
pub use presets::{
    BUILTIN_THEMES, BuiltinTheme, CUSTOM_THEMES_MAX, CustomTheme, Look, RetiredTheme,
    STORED_THEMES_MAX, THEME_NAME_MAX, ThemeRef, clean_theme_name, find_custom, retired_theme,
    themes_from_json, themes_to_json, unique_theme_name,
};
pub use scale::{
    icon_scale, icon_size, radius, radius_scale, scaled_radius, set_icon_scale, set_radius_scale,
    set_thread_icon_scale, set_thread_radius_scale,
};
pub use schemes::{
    ColorScheme, HIGH_CONTRAST, Palette, SCHEMES, Shade, active_palette as palette,
    active_scheme as scheme, active_shade as shade, default_scheme, palettes, scheme_by_id,
    set_active_scheme, set_active_shade, set_customization, set_thread_scheme, set_thread_shade,
    with_active_palette,
};

const FONT_FAMILY: &str = "Google Sans Flex";
const MONO_FAMILIES: [&str; 2] = ["Cascadia Code", "Consolas"];
const BASE_FONT_SIZE: f32 = 14.;
const FONT_FILES: [&[u8]; 4] = [
    include_bytes!("../../app/assets/fonts/GoogleSansFlex-Regular.ttf"),
    include_bytes!("../../app/assets/fonts/GoogleSansFlex-SemiBold.ttf"),
    include_bytes!("../../app/assets/fonts/GoogleSansFlex-Bold.ttf"),
    include_bytes!("../../app/assets/fonts/GoogleSansFlex-Italic.ttf"),
];
#[cfg(target_os = "linux")]
const EMOJI_FONT: &[u8] = include_bytes!("../../app/assets/fonts/NotoColorEmoji.ttf");

/// Family used for emoji glyphs. On Linux this is the bundled CBDT face.
#[cfg(target_os = "windows")]
pub const EMOJI_FONT_FAMILY: &str = "Segoe UI Emoji";
#[cfg(target_os = "macos")]
pub const EMOJI_FONT_FAMILY: &str = "Apple Color Emoji";
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub const EMOJI_FONT_FAMILY: &str = "Noto Color Emoji";

#[cfg(target_os = "linux")]
const PLATFORM_FONT_FILES: [&[u8]; 1] =
    [include_bytes!("../../app/assets/fonts/NotoColorEmoji.ttf")];
#[cfg(not(target_os = "linux"))]
const PLATFORM_FONT_FILES: [&[u8]; 0] = [];

const WHITE: u32 = 0xffffff;
/// gpui-component's own radii (buttons, inputs, menus) before the roundness scale.
const COMPONENT_RADIUS: f32 = 6.;
const COMPONENT_RADIUS_LG: f32 = 10.;
/// gpui-component squares its "full" radius (switch thumbs, badges) when the
/// theme radius is exactly zero; the sharpest step keeps a sub-pixel radius so
/// circles stay round.
const MIN_COMPONENT_RADIUS: f32 = 0.5;
const CLOSE_BUTTON_ICON: u32 = 0xffffff;

pub fn color(hex: u32) -> Hsla {
    rgb(hex).into()
}

/// One value of the active palette, read without copying the palette.
fn pick<R>(read: impl FnOnce(&Palette) -> R) -> R {
    with_active_palette(read)
}

fn color_with_alpha(hex: u32) -> Hsla {
    rgba(hex).into()
}

pub fn load_fonts(cx: &mut App) {
    let fonts = FONT_FILES
        .iter()
        .chain(PLATFORM_FONT_FILES.iter())
        .map(|bytes| Cow::Borrowed(*bytes))
        .collect();
    let _ = cx.text_system().add_fonts(fonts);
}

pub fn apply(cx: &mut App) {
    let installed = cx.text_system().all_font_names();
    let mono = MONO_FAMILIES
        .iter()
        .find(|family| installed.iter().any(|name| name == *family))
        .map(|family| SharedString::from(*family));
    let mode = if pick(|palette| palette.shade).is_dark() {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    Theme::change(mode, None, cx);
    Theme::update(cx, |theme| {
        theme.font_family = FONT_FAMILY.into();
        theme.font_size = px(BASE_FONT_SIZE);
        if let Some(mono) = mono {
            theme.mono_font_family = mono;
        }
        theme.radius = px(scaled_radius(COMPONENT_RADIUS).max(MIN_COMPONENT_RADIUS));
        theme.radius_lg = px(scaled_radius(COMPONENT_RADIUS_LG).max(MIN_COMPONENT_RADIUS));
        let colors = &mut theme.colors;
        colors.background = color(pick(|palette| palette.background));
        colors.foreground = color(pick(|palette| palette.foreground));
        colors.border = color(pick(|palette| palette.border));
        colors.muted = color(pick(|palette| palette.border));
        colors.muted_foreground = color(pick(|palette| palette.text_muted));
        colors.sidebar = color(pick(|palette| palette.surface));
        colors.sidebar_foreground = color(pick(|palette| palette.foreground));
        colors.sidebar_border = color(pick(|palette| palette.border));
        colors.sidebar_accent = color(pick(|palette| palette.popup_hover));
        colors.sidebar_accent_foreground = color(pick(|palette| palette.foreground));
        colors.sidebar_primary = color(pick(|palette| palette.accent));
        colors.popover = color(pick(|palette| palette.popup));
        colors.popover_foreground = color(pick(|palette| palette.foreground));
        colors.accent = color(pick(|palette| palette.surface_raised));
        colors.accent_foreground = color(pick(|palette| palette.foreground));
        colors.secondary = color(pick(|palette| palette.surface_raised));
        colors.secondary_hover = color(pick(|palette| palette.border_strong));
        colors.secondary_active = color(pick(|palette| palette.border_strong));
        colors.secondary_foreground = color(pick(|palette| palette.foreground));
        colors.primary = color(pick(|palette| palette.accent));
        colors.primary_hover = color(pick(|palette| palette.accent_text));
        colors.primary_active = color(pick(|palette| palette.accent_strong));
        colors.primary_foreground = color(pick(|palette| palette.on_accent));
        colors.link = color(pick(|palette| palette.accent_text));
        colors.link_hover = color(pick(|palette| palette.accent_soft));
        colors.link_active = color(pick(|palette| palette.accent_strong));
        colors.ring = color(pick(|palette| palette.accent));
        colors.caret = color(pick(|palette| palette.accent));
        colors.input = color(pick(|palette| palette.border_strong));
        colors.selection = color_with_alpha(pick(|palette| palette.selection));
        colors.title_bar = color(pick(|palette| palette.background));
        colors.title_bar_border = color(pick(|palette| palette.border));
        colors.status_bar = color(pick(|palette| palette.background));
        colors.status_bar_border = color(pick(|palette| palette.border));
        colors.success = color(pick(|palette| palette.green));
        colors.warning = color(pick(|palette| palette.amber));
        colors.danger = color(pick(|palette| palette.close_button_hover));
        colors.danger_active = color(pick(|palette| palette.close_button_pressed));
        colors.danger_foreground = color(CLOSE_BUTTON_ICON);
        colors.drop_target = color_with_alpha(pick(|palette| palette.drop_background));
        colors.window_border = color(pick(|palette| palette.border));
        colors.scrollbar_thumb = color(pick(|palette| palette.border_strong));
        colors.scrollbar_thumb_hover = color(pick(|palette| palette.text_faint));
        colors.list = color(pick(|palette| palette.background));
        colors.list_hover = color(pick(|palette| palette.row_hover));
        colors.list_active = color(pick(|palette| palette.surface_raised));
    });
    cx.set_global(elevation_tokens());
}

fn elevation_tokens() -> ElevationTokens {
    let flyout = Elevation {
        fill: color(pick(|palette| palette.popup)),
        hover: color(pick(|palette| palette.popup_hover)),
        shadow: elevation::shadow16(),
    };
    let nested_flyout = Elevation {
        fill: color(pick(|palette| palette.popup_nested)),
        hover: color(pick(|palette| palette.popup_nested_hover)),
        shadow: elevation::shadow16(),
    };
    ElevationTokens {
        flyouts: vec![flyout.clone(), nested_flyout],
        dialog: Elevation {
            shadow: elevation::shadow64(),
            ..flyout.clone()
        },
        toast: Elevation {
            shadow: elevation::shadow8(),
            ..flyout
        },
    }
}

pub fn flyout_shadow() -> Vec<BoxShadow> {
    elevation::shadow16()
}

pub fn dialog_shadow() -> Vec<BoxShadow> {
    elevation::shadow64()
}

pub fn toast_shadow() -> Vec<BoxShadow> {
    elevation::shadow8()
}

pub fn popup_nested() -> Hsla {
    color(pick(|palette| palette.popup_nested))
}

pub trait ElevatedSurface: Styled + Sized {
    fn flyout_surface(self) -> Self {
        self.bg(popup()).shadow(flyout_shadow())
    }

    fn nested_flyout_surface(self) -> Self {
        self.bg(popup_nested()).shadow(flyout_shadow())
    }

    fn dialog_surface(self) -> Self {
        self.bg(popup()).shadow(dialog_shadow())
    }

    fn toast_surface(self) -> Self {
        self.bg(popup()).shadow(toast_shadow())
    }
}

impl<T: Styled + Sized> ElevatedSurface for T {}

pub fn font_family() -> SharedString {
    FONT_FAMILY.into()
}

pub fn background() -> Hsla {
    color(pick(|palette| palette.background))
}

pub fn background_hex() -> u32 {
    pick(|palette| palette.background)
}

pub fn toast_mention_fill() -> Hsla {
    color(pick(|palette| palette.toast_mention))
}

pub fn surface() -> Hsla {
    color(pick(|palette| palette.surface))
}

pub fn surface_raised() -> Hsla {
    color(pick(|palette| palette.surface_raised))
}

pub fn row_hover() -> Hsla {
    color(pick(|palette| palette.row_hover))
}

pub fn popup() -> Hsla {
    color(pick(|palette| palette.popup))
}

pub fn popup_hover() -> Hsla {
    color(pick(|palette| palette.popup_hover))
}

pub fn reply_surface() -> Hsla {
    color(pick(|palette| palette.reply_surface))
}

pub fn border() -> Hsla {
    color(pick(|palette| palette.border))
}

pub fn selection() -> Hsla {
    color_with_alpha(pick(|palette| palette.selection))
}

pub fn border_strong() -> Hsla {
    color(pick(|palette| palette.border_strong))
}

pub fn text() -> Hsla {
    color(pick(|palette| palette.foreground))
}

pub fn text_strong() -> Hsla {
    color(pick(|palette| palette.text_strong))
}

pub fn text_soft() -> Hsla {
    color(pick(|palette| palette.text_soft))
}

pub fn text_muted() -> Hsla {
    color(pick(|palette| palette.text_muted))
}

pub fn text_faint() -> Hsla {
    color(pick(|palette| palette.text_faint))
}

pub fn accent() -> Hsla {
    color(pick(|palette| palette.accent))
}

pub fn accent_text() -> Hsla {
    color(pick(|palette| palette.accent_text))
}

pub fn accent_soft() -> Hsla {
    color(pick(|palette| palette.accent_soft))
}

pub fn on_accent() -> Hsla {
    color(pick(|palette| palette.on_accent))
}

pub fn bubble_own() -> Hsla {
    color(pick(|palette| palette.bubble_own))
}

pub fn bubble_other() -> Hsla {
    color(pick(|palette| palette.bubble_other))
}

pub fn reaction_on_own() -> Hsla {
    color(pick(|palette| palette.reaction_on_own))
}

pub fn white() -> Hsla {
    color(WHITE)
}

pub fn mention_background(own: bool) -> Hsla {
    color(if own {
        pick(|palette| palette.mention_background_own)
    } else {
        pick(|palette| palette.mention_background)
    })
}

pub fn own_meta() -> Hsla {
    color(pick(|palette| palette.own_meta))
}

pub fn own_read() -> Hsla {
    color(pick(|palette| palette.own_read))
}

pub fn mention_text() -> Hsla {
    color(pick(|palette| palette.accent_soft))
}

pub fn drop_background() -> Hsla {
    color_with_alpha(pick(|palette| palette.drop_background))
}

pub fn code_surface() -> Hsla {
    color_with_alpha(pick(|palette| palette.code_surface))
}

pub fn code_header_border() -> Hsla {
    color_with_alpha(pick(|palette| palette.code_header_border))
}

pub fn inline_code_fill(own: bool) -> Hsla {
    color_with_alpha(if own {
        pick(|palette| palette.inline_code_fill_own)
    } else {
        pick(|palette| palette.inline_code_fill)
    })
}

pub fn quote_fill() -> Hsla {
    color_with_alpha(pick(|palette| palette.quote_fill))
}

pub fn inline_code_border() -> Hsla {
    color_with_alpha(pick(|palette| palette.inline_code_border))
}

pub fn code_frame() -> Hsla {
    color_with_alpha(pick(|palette| palette.code_frame))
}

pub fn table_header() -> Hsla {
    color_with_alpha(pick(|palette| palette.table_header))
}

pub fn rule(own: bool) -> Hsla {
    if own {
        color(pick(|palette| palette.rule_own))
    } else {
        border_strong()
    }
}

pub fn badge_muted() -> Hsla {
    color(pick(|palette| palette.badge_muted))
}

pub fn green() -> Hsla {
    color(pick(|palette| palette.green))
}

pub fn red() -> Hsla {
    color(pick(|palette| palette.red))
}

pub fn red_soft() -> Hsla {
    color(pick(|palette| palette.red_soft))
}

pub fn red_tint() -> Hsla {
    color(pick(|palette| palette.red_tint))
}

pub fn amber() -> Hsla {
    color(pick(|palette| palette.amber))
}

pub fn out_of_office() -> Hsla {
    color(pick(|palette| palette.out_of_office))
}

pub fn meeting_avatar() -> Hsla {
    color(pick(|palette| palette.meeting_avatar))
}

pub fn bot_avatar() -> Hsla {
    color(pick(|palette| palette.bot_avatar))
}

pub fn avatar_color(index: usize) -> Hsla {
    let palette = pick(|palette| palette.avatar_palette);
    color(palette[index % palette.len()])
}

/// Colour of the calendar at `index` in the calendar list: Outlook (0) takes the
/// accent, every further calendar the next avatar palette colour.
pub fn calendar_color(index: usize) -> Hsla {
    match index {
        0 => accent(),
        index => avatar_color(index - 1),
    }
}

pub fn avatar_palette_len() -> usize {
    pick(|palette| palette.avatar_palette).len()
}

#[cfg(test)]
mod tests {
    use super::{
        SCHEMES, Shade, avatar_color, avatar_palette_len, color, elevation_tokens,
        set_thread_scheme, set_thread_shade,
    };

    #[test]
    fn calendar_colors_start_with_the_accent_then_follow_the_palette() {
        assert_eq!(super::calendar_color(0), super::accent());
        assert_eq!(super::calendar_color(1), avatar_color(0));
        assert_eq!(
            super::calendar_color(1 + avatar_palette_len()),
            avatar_color(0)
        );
    }

    #[test]
    fn avatar_colors_wrap_around_the_palette() {
        assert_eq!(avatar_color(0), avatar_color(avatar_palette_len()));
        assert_ne!(avatar_color(0), avatar_color(1));
    }

    #[test]
    fn flyout_over_a_dialog_takes_a_lighter_fill_than_the_dialog() {
        for scheme in SCHEMES {
            for shade in Shade::ALL {
                set_thread_scheme(Some(scheme.id));
                set_thread_shade(Some(shade));
                let palette = scheme.palette(shade);
                let tokens = elevation_tokens();
                assert_eq!(tokens.dialog.fill, color(palette.popup));
                assert_eq!(tokens.flyout_at(0).fill, color(palette.popup));
                let nested = tokens.flyout_at(1);
                assert_eq!(nested.fill, color(palette.popup_nested));
                assert_ne!(nested.hover, nested.fill);
                if shade == Shade::Dark {
                    assert!(nested.fill.l > tokens.dialog.fill.l);
                    assert!(nested.hover.l > nested.fill.l);
                    assert_ne!(nested.fill, color(palette.popup_hover));
                }
            }
        }
        set_thread_scheme(None);
        set_thread_shade(None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn bundled_emoji_font_is_cbdt_noto() {
        let bytes = include_bytes!("../../app/assets/fonts/NotoColorEmoji.ttf");
        assert!(bytes.windows(4).any(|window| window == b"CBDT"));
        assert!(bytes.windows(4).any(|window| window == b"CBLC"));
        assert!(!bytes.windows(4).any(|window| window == b"COLR"));
        let postscript: Vec<u8> = "NotoColorEmoji"
            .encode_utf16()
            .flat_map(|unit| unit.to_be_bytes())
            .collect();
        assert!(
            bytes
                .windows(postscript.len())
                .any(|window| window == postscript)
        );
    }

    #[test]
    fn fluent_shadow_blur_is_halved_for_gpui() {
        let shadow = super::flyout_shadow();
        assert_eq!(shadow[0].blur_radius, gpui_kit::px(1.));
        assert_eq!(shadow[1].offset.y, gpui_kit::px(8.));
        assert_eq!(shadow[1].blur_radius, gpui_kit::px(8.));
        assert_eq!(super::dialog_shadow()[1].blur_radius, gpui_kit::px(32.));
    }
}
