//! Only for short descriptions. Targets, comparisons, receipts and machine
//! inputs use the original value. Extremely small measurements must not
//! disappear through rounding to a fixed number of decimal places.
pub fn summary(number: f64) -> String {
    if !number.is_finite() {
        return "暂无".into();
    }
    if number == 0.0 {
        return "0".into();
    }
    let rounded = rounded(number);
    // Preserve a finite value near the numeric limit if rounding overflowed.
    let short = if rounded.is_finite() && rounded != 0.0 {
        rounded
    } else {
        number
    };
    let label = exact(short);
    if short == number {
        label
    } else {
        format!("约 {label}")
    }
}

pub fn exact(value: f64) -> String {
    if value == 0.0 || (1e-9..1e12).contains(&value.abs()) {
        value.to_string()
    } else {
        format!("{value:e}")
    }
}

fn rounded(number: f64) -> f64 {
    format!("{number:.7e}").parse::<f64>().unwrap_or(number)
}

pub fn close_to_limit(number: f64, limit: f64) -> bool {
    number != limit && rounded(number) == rounded(limit)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn summary_marks_only_actual_rounding_and_keeps_small_measurements() {
        assert_eq!(summary(0.1 * 0.1), "约 0.01");
        assert_eq!(summary(0.01), "0.01");
        assert!(close_to_limit(0.1 * 0.1, 0.01));
        assert!(!close_to_limit(0.01, 0.01));
        assert!(!close_to_limit(0.01001, 0.01));
        assert_eq!(summary(-1.234567891e-17), "约 -1.2345679e-17");
        assert_eq!(summary(100.0), "100");
        assert_eq!(summary(-0.0), "0");
        assert_eq!(summary(1e-24), "1e-24");
        assert_eq!(summary(f64::INFINITY), "暂无");
        assert_eq!(summary(f64::MAX), "约 1.7976931e308");
        assert_eq!(summary(-f64::MAX), "约 -1.7976931e308");
        assert_eq!(summary(f64::from_bits(1)), "5e-324");
    }
}
