use serde_json::Number;

/// Compare finite JSON decimal values without passing integers through a float.
/// arbitrary_precision preserves response lexemes before this interpretation.
pub(crate) fn equal(left: &Number, right: &Number) -> bool {
    left == right || canonical(left) == canonical(right)
}

fn canonical(value: &Number) -> (bool, String, String) {
    let text = value.as_str();
    let (negative, unsigned) = text.strip_prefix('-').map_or((false, text), |s| (true, s));
    let (mantissa, exponent) = unsigned.split_once(['e', 'E']).unwrap_or((unsigned, "0"));
    let fraction = mantissa
        .split_once('.')
        .map_or(0, |(_, fraction)| fraction.len());
    let digits = mantissa.replace('.', "");
    let digits = digits.trim_start_matches('0');
    if digits.is_empty() {
        return (false, "0".into(), "0".into());
    }
    let significant = digits.trim_end_matches('0');
    let offset = (digits.len() - significant.len()) as i128 - fraction as i128;
    (
        negative,
        significant.into(),
        shifted_exponent(exponent, offset),
    )
}

fn shifted_exponent(exponent: &str, offset: i128) -> String {
    let negative = exponent.starts_with('-');
    let digits = exponent
        .trim_start_matches(['-', '+'])
        .trim_start_matches('0');
    let digits = if digits.is_empty() { "0" } else { digits };
    let other = offset.unsigned_abs().to_string();
    let other_negative = offset < 0;
    let (negative, magnitude) = if negative == other_negative {
        (negative, unsigned_arithmetic(digits, &other, false))
    } else if (digits.len(), digits) >= (other.len(), other.as_str()) {
        (negative, unsigned_arithmetic(digits, &other, true))
    } else {
        (other_negative, unsigned_arithmetic(&other, digits, true))
    };
    if negative && magnitude != "0" {
        format!("-{magnitude}")
    } else {
        magnitude
    }
}

// Subtraction is used only with left >= right. Arithmetic is linear in the
// lexical exponent length, including exponents too large for machine integers.
fn unsigned_arithmetic(left: &str, right: &str, subtract: bool) -> String {
    let mut left = left.bytes().rev();
    let mut right = right.bytes().rev();
    let mut carry = 0i16;
    let mut output = Vec::new();
    loop {
        let a = left.next();
        let b = right.next();
        if a.is_none() && b.is_none() {
            break;
        }
        let a = i16::from(a.unwrap_or(b'0') - b'0');
        let b = i16::from(b.unwrap_or(b'0') - b'0');
        let value = if subtract {
            a - b + carry
        } else {
            a + b + carry
        };
        if subtract {
            output.push((value.rem_euclid(10) as u8) + b'0');
            carry = if value < 0 { -1 } else { 0 };
        } else {
            output.push((value % 10) as u8 + b'0');
            carry = value / 10;
        }
    }
    if carry > 0 {
        output.push(carry as u8 + b'0');
    }
    while output.len() > 1 && output.last() == Some(&b'0') {
        output.pop();
    }
    output.reverse();
    String::from_utf8(output).expect("decimal arithmetic emits ASCII digits")
}

#[cfg(test)]
mod tests {
    use crate::source::{int32, same_scalar};
    use serde_json::{Value, json};

    fn number(text: &str) -> Value {
        serde_json::from_str(text).unwrap()
    }

    #[test]
    fn identical_lexemes_and_canonical_fallback_preserve_exact_equality() {
        for text in [
            "0",
            "-0",
            "1.000",
            "9007199254740993",
            "18446744073709551615",
            "1e10000000000000000000000000000000000000000",
        ] {
            let Value::Number(value) = number(text) else {
                unreachable!()
            };
            assert!(super::equal(&value, &value.clone()));
        }
        for left in ["-0", "0.00", "1", "1.00", "1e0", "9007199254740993"] {
            for right in [
                "0",
                "-0.0",
                "1.0",
                "10e-1",
                "9007199254740992",
                "9007199254740993.0",
            ] {
                let (Value::Number(left), Value::Number(right)) = (number(left), number(right))
                else {
                    unreachable!()
                };
                assert_eq!(
                    super::equal(&left, &right),
                    super::canonical(&left) == super::canonical(&right)
                );
            }
        }
    }

    #[test]
    fn exact_numbers_preserve_integer_boundaries_and_decimal_equality() {
        for (left, right) in [
            ("14", "14.0"),
            ("14.000", "1.4e1"),
            ("-0.0", "0"),
            ("9007199254740993", "9007199254740993.0"),
            ("-9007199254740993", "-9007199254740993.0"),
            ("9223372036854775807", "9223372036854775807.00"),
            ("-9223372036854775808", "-9.223372036854775808e18"),
            ("18446744073709551615", "18446744073709551615.0"),
            (
                "0.1000000000000000000000001",
                "1.000000000000000000000001e-1",
            ),
            (
                "1e10000000000000000000000000000000000000000",
                "10e9999999999999999999999999999999999999999",
            ),
            (
                "1e-10000000000000000000000000000000000000000",
                "0.1e-9999999999999999999999999999999999999999",
            ),
        ] {
            assert!(
                same_scalar(&number(left), &number(right)),
                "{left} != {right}"
            );
        }
        for (left, right) in [
            ("9007199254740992", "9007199254740993"),
            ("-9007199254740992", "-9007199254740993"),
            ("9007199254740992", "9007199254740993.0"),
            ("9223372036854775807", "9223372036854775808"),
            ("18446744073709551615", "18446744073709551614"),
            ("-9223372036854775808", "-9223372036854775807"),
            ("1.000000000000000000000001", "1"),
        ] {
            assert!(
                !same_scalar(&number(left), &number(right)),
                "{left} == {right}"
            );
        }
        assert!(!same_scalar(&json!(14), &json!("14")));
        assert!(!same_scalar(&json!(1), &json!(true)));
        assert_eq!(int32(&number("1.000000000000000000000001")), None);
        assert_eq!(int32(&number("2147483647.0")), Some(i32::MAX.into()));
    }
}
