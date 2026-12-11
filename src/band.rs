// SPDX-License-Identifier: GPL-3.0-or-later
//! The two bands the radio alternates between.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Band {
    B1090,
    B433,
}

impl Band {
    pub fn name(self) -> &'static str {
        match self {
            Band::B1090 => "1090",
            Band::B433 => "433",
        }
    }
}
