//! Byte sizes such as `5MB`. Units are powers of 1024, like `rsync`, `du` and
//! `journalctl` use.

use std::{fmt, str::FromStr};

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, JsonSchema)]
#[schemars(with = "String", extend("pattern" = r"^[0-9]+(\.[0-9]+)? ?([KMGTkmgt]?[Bb])$"))]
pub struct Size(pub u64);

const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];

impl FromStr for Size {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let bad = || format!("`{text}` is not a size; write it like 500MB or 1.5GB");
        let trimmed = text.trim();
        let split = trimmed.find(|c: char| c.is_ascii_alphabetic()).ok_or_else(bad)?;
        let number: f64 = trimmed[..split].trim().parse().map_err(|_| bad())?;
        let unit = trimmed[split..].to_ascii_uppercase();
        let power = UNITS.iter().position(|name| *name == unit).ok_or_else(bad)?;
        if !number.is_finite() || number < 0.0 {
            return Err(bad());
        }
        Ok(Self((number * 1024f64.powi(power as i32)).round() as u64))
    }
}

impl fmt::Display for Size {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut value = self.0 as f64;
        let mut unit = 0;
        while value >= 1024.0 && unit < UNITS.len() - 1 {
            value /= 1024.0;
            unit += 1;
        }
        if unit == 0 || value.fract() < 0.05 {
            f.pad(&format!("{value:.0} {}", UNITS[unit]))
        } else {
            f.pad(&format!("{value:.1} {}", UNITS[unit]))
        }
    }
}

impl<'de> Deserialize<'de> for Size {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?.parse().map_err(D::Error::custom)
    }
}

impl Serialize for Size {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string().replace(' ', ""))
    }
}

#[cfg(test)]
mod tests {
    use super::Size;

    #[test]
    fn parses_and_prints() {
        assert_eq!("5MB".parse(), Ok(Size(5 * 1024 * 1024)));
        assert_eq!("1.5 gb".parse(), Ok(Size(1536 * 1024 * 1024)));
        assert_eq!(Size(1536 * 1024 * 1024).to_string(), "1.5 GB");
        assert_eq!(Size(12).to_string(), "12 B");
        for bad in ["5", "MB", "-1MB", "5XB", ""] {
            assert!(bad.parse::<Size>().is_err(), "{bad}");
        }
    }
}
