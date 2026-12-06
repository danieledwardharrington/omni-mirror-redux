//! Material Design 3 theme tokens, layout modes, and reusable widgets for Omni Mirror.

use iced::theme::Palette;
use iced::{Color, Theme};
use serde::{Deserialize, Serialize};

/// Application color scheme preference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
}

/// Top-level workspace layout preference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum LayoutMode {
    /// Multi-panel studio with navigation rail, device sidebar, stage, and inspector.
    #[default]
    Studio,
    /// Compact device-hugging viewport with collapsible minimal controls.
    Lean,
}

/// Material Design 3 tonal color palette.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MaterialPalette {
    pub surface: Color,
    pub surface_container: Color,
    pub surface_container_high: Color,
    pub on_surface: Color,
    pub on_surface_variant: Color,
    pub primary: Color,
    pub on_primary: Color,
    pub secondary_container: Color,
    pub outline_variant: Color,
    pub success: Color,
    pub warning: Color,
    pub error: Color,
}

impl MaterialPalette {
    /// Returns the palette corresponding to a [`ThemeMode`].
    pub fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Dark => Self::dark(),
            ThemeMode::Light => Self::light(),
        }
    }

    /// Default Material Design 3 dark tonal palette.
    pub fn dark() -> Self {
        Self {
            surface: iced::color!(0x11, 0x13, 0x18),
            surface_container: iced::color!(0x1d, 0x20, 0x26),
            surface_container_high: iced::color!(0x28, 0x2b, 0x33),
            on_surface: iced::color!(0xe2, 0xe2, 0xe9),
            on_surface_variant: iced::color!(0xc4, 0xc6, 0xd0),
            primary: iced::color!(0xa8, 0xc7, 0xfa),
            on_primary: iced::color!(0x06, 0x2e, 0x6f),
            secondary_container: iced::color!(0x39, 0x44, 0x57),
            outline_variant: iced::color!(0x3e, 0x42, 0x4c),
            success: iced::color!(0x81, 0xc9, 0x95),
            warning: iced::color!(0xfb, 0xbc, 0x04),
            error: iced::color!(0xf2, 0xb8, 0xb5),
        }
    }

    /// Material Design 3 light tonal palette.
    pub fn light() -> Self {
        Self {
            surface: iced::color!(0xf8, 0xf9, 0xfa),
            surface_container: iced::color!(0xff, 0xff, 0xff),
            surface_container_high: iced::color!(0xe9, 0xee, 0xf6),
            on_surface: iced::color!(0x1f, 0x1f, 0x1f),
            on_surface_variant: iced::color!(0x44, 0x47, 0x46),
            primary: iced::color!(0x0b, 0x57, 0xd0),
            on_primary: iced::color!(0xff, 0xff, 0xff),
            secondary_container: iced::color!(0xd3, 0xe3, 0xfd),
            outline_variant: iced::color!(0xc4, 0xc7, 0xc5),
            success: iced::color!(0x14, 0x6c, 0x2e),
            warning: iced::color!(0xb0, 0x60, 0x00),
            error: iced::color!(0xb3, 0x26, 0x1e),
        }
    }

    /// Converts this tonal palette into an Iced custom [`Theme`].
    pub fn into_iced_theme(self, mode: ThemeMode) -> Theme {
        let name = match mode {
            ThemeMode::Dark => "Omni Material Dark",
            ThemeMode::Light => "Omni Material Light",
        };
        Theme::custom(
            name.to_owned(),
            Palette {
                background: self.surface,
                text: self.on_surface,
                primary: self.primary,
                success: self.success,
                warning: self.warning,
                danger: self.error,
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_is_default_theme_and_studio_is_default_layout() {
        assert_eq!(ThemeMode::default(), ThemeMode::Dark);
        assert_eq!(LayoutMode::default(), LayoutMode::Studio);
    }

    #[test]
    fn creates_distinct_dark_and_light_iced_themes() {
        let dark = MaterialPalette::dark();
        let light = MaterialPalette::light();
        assert_ne!(dark.surface, light.surface);
        assert_ne!(dark.primary, light.primary);
    }
}
