//! Prices: the API stores integer paise; people read and type rupees.

/// `45050` → `"₹450.50"`, `13967000` → `"₹1,39,670"`.
pub fn rupees(paise: i64) -> String {
    let whole = grouped(paise / 100);
    if paise % 100 == 0 {
        format!("₹{whole}")
    } else {
        format!("₹{whole}.{:02}", paise % 100)
    }
}

/// Commas the Indian way: the last three digits, then every two.
fn grouped(n: i64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, d) in digits.chars().enumerate() {
        let left = digits.len() - i;
        if i > 0 && left >= 3 && left % 2 == 1 {
            out.push(',');
        }
        out.push(d);
    }
    out
}

/// What a person types (`"450"`, `"₹450.5"`) → paise. Up to two decimals,
/// digits only; anything else is `None`.
pub fn parse_rupees(input: &str) -> Option<i64> {
    let s = input.trim().trim_start_matches('₹').trim();
    let (whole, frac) = s.split_once('.').unwrap_or((s, ""));
    let digits = |p: &str| p.chars().all(|c| c.is_ascii_digit());
    if whole.is_empty() && frac.is_empty() || !digits(whole) || !digits(frac) || frac.len() > 2 {
        return None;
    }
    let whole: i64 = if whole.is_empty() {
        0
    } else {
        whole.parse().ok()?
    };
    let frac: i64 = match frac.len() {
        0 => 0,
        1 => frac.parse::<i64>().ok()? * 10,
        _ => frac.parse().ok()?,
    };
    whole.checked_mul(100)?.checked_add(frac)
}

#[cfg(test)]
mod tests {
    use super::{parse_rupees, rupees};

    #[test]
    fn formats_paise_as_rupees() {
        assert_eq!(rupees(45_000), "₹450");
        assert_eq!(rupees(45_050), "₹450.50");
        assert_eq!(rupees(5), "₹0.05");
        assert_eq!(rupees(99_900), "₹999");
        assert_eq!(rupees(139_150), "₹1,391.50");
        assert_eq!(rupees(13_967_000), "₹1,39,670");
        assert_eq!(rupees(1_234_567_800), "₹1,23,45,678");
    }

    #[test]
    fn parses_what_people_type() {
        assert_eq!(parse_rupees("450"), Some(45_000));
        assert_eq!(parse_rupees(" ₹450.5 "), Some(45_050));
        assert_eq!(parse_rupees("450.05"), Some(45_005));
        assert_eq!(parse_rupees("0.99"), Some(99));
        for bad in ["", "abc", "4.505", "-5", "1,000", "₹", "."] {
            assert_eq!(parse_rupees(bad), None, "{bad}");
        }
    }
}
