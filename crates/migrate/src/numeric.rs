use serde_json::{Value, json};

pub(crate) fn number_equal(a: &Value, b: &Value) -> bool {
    if a == b {
        return true;
    }
    let (Some(a), Some(b)) = (a.as_number(), b.as_number()) else {
        return false;
    };
    match (
        decimal_identity(&a.to_string()),
        decimal_identity(&b.to_string()),
    ) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

// Compare decimal values without rounding either observation through binary64.
fn decimal_identity(number: &str) -> Option<(bool, String, i128)> {
    let negative = number.starts_with('-');
    let unsigned = number.strip_prefix('-').unwrap_or(number);
    let (coefficient, exponent) = match unsigned.split_once(['e', 'E']) {
        Some((coefficient, exponent)) => (coefficient, exponent.parse::<i128>().ok()?),
        None => (unsigned, 0),
    };
    let (whole, fraction) = coefficient.split_once('.').unwrap_or((coefficient, ""));
    let mut digits = format!("{whole}{fraction}")
        .trim_start_matches('0')
        .to_owned();
    if digits.is_empty() {
        return Some((false, "0".into(), 0));
    }
    let trailing = digits.len() - digits.trim_end_matches('0').len();
    digits.truncate(digits.len() - trailing);
    let scale = exponent
        .checked_sub(fraction.len() as i128)?
        .checked_add(trailing as i128)?;
    Some((negative, digits, scale))
}

pub(crate) fn int32(value: &Value) -> Option<i32> {
    let number = value.as_f64()?;
    if !number.is_finite()
        || number < i32::MIN as f64
        || number > i32::MAX as f64
        || number.fract() != 0.0
    {
        return None;
    }
    let integer = number as i32;
    number_equal(value, &json!(integer)).then_some(integer)
}
