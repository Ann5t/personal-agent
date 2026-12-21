//! Compare the decimal inputs the user can see. No binary epsilon or
//! rounding to display precision is allowed at the tolerance boundary.
use super::*;
use num_bigint::BigInt;

struct Decimal {
    units: BigInt,
    exponent: i32,
}

impl Decimal {
    fn read(value: &Value) -> Result<Self> {
        let raw = value.as_number().context("not a measurement")?.to_string();
        // Bound both input size and scale before allocating any powers of ten.
        ensure!(raw.len() <= 512, "measurement too long");
        let (base, exponent) = match raw.split_once(['e', 'E']) {
            Some((base, e)) => (base, e.parse::<i32>()?),
            None => (raw.as_str(), 0),
        };
        ensure!((-512..=512).contains(&exponent), "measurement exponent");
        let fraction = base.split_once('.').map_or(0, |(_, rest)| rest.len());
        Ok(Self {
            units: base.replace('.', "").parse()?,
            exponent: exponent - i32::try_from(fraction)?,
        })
    }
    fn scaled(self, exponent: i32) -> BigInt {
        self.units * BigInt::from(10).pow((self.exponent - exponent) as u32)
    }
}

pub(super) fn validate(value: &Value, absolute: bool) -> Result<()> {
    let n = Decimal::read(value)?;
    ensure!(
        !absolute || n.units.sign() != num_bigint::Sign::Minus,
        "absolute tolerance"
    );
    ensure!(
        value.as_f64().is_some_and(f64::is_finite),
        "measurement overflow"
    );
    Ok(())
}

pub(super) fn difference(
    a: &Value,
    b: &Value,
    tolerance: Option<&Value>,
) -> Result<(Value, Option<bool>)> {
    let a = Decimal::read(a)?;
    let b = Decimal::read(b)?;
    let limit = tolerance.map(Decimal::read).transpose()?;
    // Keep whole units when every input is in positive-exponent notation.
    // The serializer below only needs to insert a fractional point.
    let exponent = 0
        .min(a.exponent)
        .min(b.exponent)
        .min(limit.as_ref().map_or(0, |n| n.exponent));
    let delta = a.scaled(exponent) - b.scaled(exponent);
    let within = limit.map(|limit| {
        let limit = limit.scaled(exponent);
        delta <= limit && delta >= -limit
    });
    let negative = delta.sign() == num_bigint::Sign::Minus;
    let mut digits = delta.magnitude().to_string();
    let places = (-exponent) as usize;
    if places > 0 {
        if places >= digits.len() {
            digits.insert_str(0, &"0".repeat(1 + places - digits.len()));
        }
        digits.insert(digits.len() - places, '.');
        digits.truncate(digits.trim_end_matches('0').trim_end_matches('.').len());
    }
    if negative {
        digits.insert(0, '-');
    }
    let error: Value = serde_json::from_str(&digits)?;
    ensure!(error.as_f64().is_some_and(f64::is_finite), "overflow");
    Ok((error, within))
}
