//! Exact decimal arithmetic for sums, averages and number formatting.
//!
//! A stored number is read as its shortest decimal form, which is what the person
//! sees, and added in integers, so a total never picks up binary rounding.
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Decimal {
    units: i128,
    scale: u32,
}

/// Largest number of fraction digits kept.
pub const MAX_SCALE: u32 = 30;

impl Decimal {
    pub const ZERO: Self = Self { units: 0, scale: 0 };

    /// Parses plain or exponent notation. `None` when it does not fit exactly.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let (mantissa, exponent) = match text.split_once(['e', 'E']) {
            Some((mantissa, exponent)) => (mantissa, exponent.parse::<i32>().ok()?),
            None => (text, 0),
        };
        let (negative, digits) = match mantissa.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, mantissa.strip_prefix('+').unwrap_or(mantissa)),
        };
        let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
        if whole.is_empty() && fraction.is_empty() {
            return None;
        }
        let mut units: i128 = 0;
        for c in whole.chars().chain(fraction.chars()) {
            units = units
                .checked_mul(10)?
                .checked_add(i128::from(c.to_digit(10)?))?;
        }
        if negative {
            units = -units;
        }
        let scale = i32::try_from(fraction.len()).ok()?.checked_sub(exponent)?;
        if scale < 0 {
            let factor = pow10(u32::try_from(-scale).ok()?)?;
            Some(Self::new(units.checked_mul(factor)?, 0))
        } else {
            let scale = u32::try_from(scale).ok()?;
            let value = Self::new(units, scale);
            (value.scale <= MAX_SCALE).then_some(value)
        }
    }

    /// The shortest decimal form of a finite double.
    pub fn from_f64(value: f64) -> Option<Self> {
        value
            .is_finite()
            .then(|| Self::parse(&format!("{value}")))?
    }

    fn new(mut units: i128, mut scale: u32) -> Self {
        while scale > 0 && units % 10 == 0 {
            units /= 10;
            scale -= 1;
        }
        Self { units, scale }
    }

    pub fn checked_add(self, other: Self) -> Option<Self> {
        let scale = self.scale.max(other.scale);
        let left = self.units.checked_mul(pow10(scale - self.scale)?)?;
        let right = other.units.checked_mul(pow10(scale - other.scale)?)?;
        Some(Self::new(left.checked_add(right)?, scale))
    }

    /// Division by a row count, rounded half away from zero to ten more digits.
    pub fn divide(self, count: i128) -> Option<Self> {
        if count <= 0 {
            return None;
        }
        let mut extra = 10.min(MAX_SCALE - self.scale);
        loop {
            if let Some(units) = self.units.checked_mul(pow10(extra)?) {
                return Some(Self::new(round_div(units, count), self.scale + extra));
            }
            extra = extra.checked_sub(1)?;
        }
    }

    /// Fixed number of fraction digits with `,` between thousands, as en-US and th-TH print.
    pub fn grouped(self, digits: u32) -> Option<String> {
        let units = if self.scale > digits {
            round_div(self.units, pow10(self.scale - digits)?)
        } else {
            self.units.checked_mul(pow10(digits - self.scale)?)?
        };
        let magnitude = units.unsigned_abs();
        let factor = pow10(digits)?.unsigned_abs();
        let whole = (magnitude / factor).to_string();
        let mut out = String::new();
        if units < 0 {
            out.push('-');
        }
        for (index, c) in whole.chars().enumerate() {
            if index > 0 && (whole.len() - index).is_multiple_of(3) {
                out.push(',');
            }
            out.push(c);
        }
        if digits > 0 {
            out.push_str(&format!(
                ".{:0width$}",
                magnitude % factor,
                width = digits as usize
            ));
        }
        Some(out)
    }
}

impl fmt::Display for Decimal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let digits = self.units.unsigned_abs().to_string();
        let sign = if self.units < 0 { "-" } else { "" };
        if self.scale == 0 {
            return write!(f, "{sign}{digits}");
        }
        let scale = self.scale as usize;
        let padded = format!("{digits:0>width$}", width = scale + 1);
        let (whole, fraction) = padded.split_at(padded.len() - scale);
        write!(f, "{sign}{whole}.{fraction}")
    }
}

fn pow10(exponent: u32) -> Option<i128> {
    10i128.checked_pow(exponent)
}

/// `divisor` is positive.
fn round_div(value: i128, divisor: i128) -> i128 {
    let quotient = value / divisor;
    if (value % divisor).unsigned_abs() * 2 >= divisor.unsigned_abs() {
        quotient + value.signum()
    } else {
        quotient
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sum(values: &[f64]) -> String {
        values
            .iter()
            .fold(Decimal::ZERO, |total, value| {
                total
                    .checked_add(Decimal::from_f64(*value).unwrap())
                    .unwrap()
            })
            .to_string()
    }

    #[test]
    fn totals_are_exact_where_floats_are_not() {
        assert_eq!(sum(&[0.1, 0.2]), "0.3");
        assert_eq!(sum(&[1.1; 10]), "11");
        assert_eq!(sum(&[-0.05, 0.02]), "-0.03");
        assert_eq!(sum(&[9_007_199_254_740_992.0, 1.0]), "9007199254740993");
    }

    #[test]
    fn grouping_rounds_half_away_from_zero() {
        let text = |value: &str, digits| Decimal::parse(value).unwrap().grouped(digits).unwrap();
        assert_eq!(text("1234.5", 2), "1,234.50");
        assert_eq!(text("1.005", 2), "1.01");
        assert_eq!(text("-1234567.5", 0), "-1,234,568");
        assert_eq!(text("0.004", 2), "0.00");
        assert_eq!(
            Decimal::parse("10").unwrap().divide(3).unwrap().to_string(),
            "3.3333333333"
        );
        assert_eq!(Decimal::parse("1e3").unwrap().to_string(), "1000");
    }
}
