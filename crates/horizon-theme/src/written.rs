//! The theme's seed as a configuration has it written: each value there or
//! not, and not yet read. Whether anything is written at all is part of
//! what a scheme is derived from, so this is what the derivation takes;
//! whoever reads a configuration file fills it in.

use crate::palette::parse_hex;
use crate::seed::HueSlot;

/// The seed as written.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Written {
    /// A hex color.
    pub surface_base: Option<String>,
    /// A hex color, or the name of one of the six hues.
    pub accent: Option<String>,
    pub text_contrast: Option<f64>,
    pub ansi: WrittenAnsi,
}

/// The six hues as written, each a hex color.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WrittenAnsi {
    pub red: Option<String>,
    pub green: Option<String>,
    pub yellow: Option<String>,
    pub blue: Option<String>,
    pub magenta: Option<String>,
    pub cyan: Option<String>,
}

impl WrittenAnsi {
    /// The value written for `slot`, if any.
    pub fn get(&self, slot: HueSlot) -> Option<&str> {
        match slot {
            HueSlot::Red => self.red.as_deref(),
            HueSlot::Green => self.green.as_deref(),
            HueSlot::Yellow => self.yellow.as_deref(),
            HueSlot::Blue => self.blue.as_deref(),
            HueSlot::Magenta => self.magenta.as_deref(),
            HueSlot::Cyan => self.cyan.as_deref(),
        }
    }

    /// Each slot's hex value, falling back to `defaults` (indexed by
    /// [`HueSlot::ALL`]) when unset or unparsable.
    pub fn resolved(&self, defaults: [u32; 6]) -> [u32; 6] {
        HueSlot::ALL.map(|slot| {
            self.get(slot)
                .and_then(parse_hex)
                .unwrap_or(defaults[slot.index()])
        })
    }
}
