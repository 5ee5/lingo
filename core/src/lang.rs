use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

/// A target language. The base language is always English.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    Es,
    Fr,
}

impl Lang {
    pub const ALL: [Lang; 2] = [Lang::Es, Lang::Fr];

    pub fn code(self) -> &'static str {
        match self {
            Lang::Es => "es",
            Lang::Fr => "fr",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Lang::Es => "Spanish",
            Lang::Fr => "French",
        }
    }

    /// Description of the variety taught, used in generation prompts.
    pub fn variety(self) -> &'static str {
        match self {
            Lang::Es => {
                "Latin American Spanish (neutral Mexican/Latin American usage: use ustedes, never vosotros; prefer Latin American vocabulary such as carro, computadora, celular, jugo)"
            }
            Lang::Fr => "standard France French",
        }
    }

    /// Characters offered as accent buttons under the answer box.
    pub fn accent_chars(self) -> &'static [&'static str] {
        match self {
            Lang::Es => &["á", "é", "í", "ó", "ú", "ñ", "ü", "¿", "¡"],
            Lang::Fr => &[
                "é", "è", "ê", "ë", "à", "â", "î", "ï", "ô", "û", "ù", "ü", "ç", "œ",
            ],
        }
    }
}

impl fmt::Display for Lang {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl FromStr for Lang {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "es" => Ok(Lang::Es),
            "fr" => Ok(Lang::Fr),
            other => Err(format!("unknown language: {other}")),
        }
    }
}

/// CEFR level.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Level {
    A1,
    A2,
    B1,
    B2,
}

impl Level {
    pub fn code(self) -> &'static str {
        match self {
            Level::A1 => "A1",
            Level::A2 => "A2",
            Level::B1 => "B1",
            Level::B2 => "B2",
        }
    }
}

impl fmt::Display for Level {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}
