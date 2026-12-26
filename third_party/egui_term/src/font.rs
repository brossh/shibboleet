use egui::{Context, FontId};

use crate::types::Size;

#[derive(Debug, Clone)]
pub struct FontSettings {
    pub font_type: FontId,
}

impl Default for FontSettings {
    fn default() -> Self {
        Self {
            font_type: FontId::monospace(14.0),
        }
    }
}

#[derive(Debug, Clone)]
pub struct TerminalFont {
    font_type: FontId,
    line_spacing: f32,
}

impl Default for TerminalFont {
    fn default() -> Self {
        Self {
            font_type: FontSettings::default().font_type,
            line_spacing: 1.0,
        }
    }
}

impl TerminalFont {
    pub fn new(settings: FontSettings) -> Self {
        Self {
            font_type: settings.font_type,
            line_spacing: 1.0,
        }
    }

    /// How far the lines are apart; 1.0 is what the font asks for.
    pub fn with_line_spacing(mut self, spacing: f32) -> Self {
        self.line_spacing = spacing.clamp(0.8, 3.0);
        self
    }

    pub fn font_type(&self) -> FontId {
        self.font_type.clone()
    }

    /// The size of a cell, a whole number of pixels so that every column and
    /// every line looks the same.
    pub fn font_measure(&self, ctx: &Context) -> Size {
        let (width, height) = ctx.fonts_mut(|f| {
            (
                f.glyph_width(&self.font_type, 'm'),
                f.row_height(&self.font_type),
            )
        });
        let pixels = ctx.pixels_per_point();
        let whole = |points: f32| (points * pixels).round().max(1.0) / pixels;

        Size::new(whole(width), whole(height * self.line_spacing))
    }

    /// The empty space above the letters of a line.
    pub fn space_above(&self, ctx: &Context, cell_height: f32) -> f32 {
        let row = ctx.fonts_mut(|f| f.row_height(&self.font_type));
        let pixels = ctx.pixels_per_point();
        ((cell_height - row) / 2.0 * pixels).round() / pixels
    }
}
