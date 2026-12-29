//! Numbers as the web page prints them.

/// `Number.prototype.toFixed`. It rounds an exact tie up in magnitude, while
/// `format!` rounds it to even: 0.125 is "0.13" on the page, not "0.12".
pub fn to_fixed(value: f64, digits: usize) -> String {
    let magnitude = value.abs();
    // A tie needs `magnitude * 10^digits` to end in .5, which for a binary
    // fraction means that `magnitude * 2^(digits + 1)` is an odd integer.
    let tie = magnitude * f64::from(1u32 << (digits + 1)) % 2.0 == 1.0;
    let rounded = if tie { magnitude.next_up() } else { magnitude };
    let sign = if value < 0.0 { "-" } else { "" };
    format!("{sign}{rounded:.digits$}")
}

/// `Number.prototype.toString`: an exponent below 1e-6.
fn to_js_string(value: f64) -> String {
    if value != 0.0 && value.abs() < 1e-6 {
        format!("{value:e}")
    } else {
        // `+ 0.0` turns -0 into 0.
        format!("{}", value + 0.0)
    }
}

/// `formatNumber`, app.js:5793.
pub fn number(value: u64) -> String {
    group(&value.to_string())
}

/// `formatNumber` of an axis tick, which may lie between two whole counts.
pub fn count(value: f64) -> String {
    if value.fract() == 0.0 {
        number(value as u64)
    } else {
        to_fixed(value, 1)
    }
}

fn group(digits: &str) -> String {
    let mut out = String::with_capacity(digits.len() * 4 / 3);
    for (ix, digit) in digits.chars().enumerate() {
        if ix > 0 && (digits.len() - ix) % 3 == 0 {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// `formatToken`, app.js:5827. The switch to billions is at 1024 million.
pub fn token(value: f64) -> String {
    if value.is_nan() {
        return "-".into();
    }
    let compact = |scaled: f64, unit: &str| {
        let text = to_fixed(scaled, 1);
        format!("{}{unit}", text.strip_suffix(".0").unwrap_or(&text))
    };
    if value > 1024.0 * 1e6 {
        format!("{}b", to_fixed(value / 1e9, 2))
    } else if value >= 1e6 {
        compact(value / 1e6, "m")
    } else if value >= 1e3 {
        compact(value / 1e3, "k")
    } else {
        to_js_string(value)
    }
}

/// `formatCost`, app.js:8139. Whole dollars from the first value that would
/// print as 1000.00.
pub fn cost(value: f64) -> String {
    if value.is_nan() {
        return "-".into();
    }
    let cents = to_fixed(value, 2);
    if cents.parse::<f64>().is_ok_and(|shown| shown < 1000.0) {
        format!("${cents}")
    } else {
        format!("${}", group(&to_fixed(value, 0)))
    }
}

/// `formatChartCostLabel`, chart-utils.js:338.
pub fn chart_cost(value: f64) -> String {
    let value = if value > 0.0 { value } else { 0.0 };
    if value == 0.0 {
        "$0".into()
    } else if value < 0.0001 {
        "<$0.0001".into()
    } else {
        format!("${}", to_fixed(value, if value < 0.01 { 4 } else { 2 }))
    }
}

/// `formatCompactCost`, app.js:2963, for axis ticks.
pub fn compact_cost(value: f64) -> String {
    let (value, digits, unit) = if value.abs() >= 1000.0 {
        (value / 1000.0, 1, "k")
    } else {
        (value, 2, "")
    };
    let digits = if value.fract() == 0.0 { 0 } else { digits };
    format!("${}{unit}", to_fixed(value, digits))
}

/// `calculatePercentage`, app.js:5852.
pub fn percent(part: f64, total: f64) -> String {
    if total == 0.0 || total.is_nan() {
        return "0.00%".into();
    }
    let share = part / total * 100.0;
    let digits = match share {
        share if share < 10.0 => 2,
        share if share < 100.0 => 1,
        _ => 0,
    };
    format!("{}%", to_fixed(share, digits))
}

/// `formatSharePercent`, app.js:2955.
pub fn share_percent(part: f64, total: f64) -> String {
    if part > 0.0 && total > 0.0 && part / total * 100.0 < 0.01 {
        "<0.01%".into()
    } else {
        percent(part, total)
    }
}

/// `formatDuration`, app.js:5861.
pub fn duration(ms: u64) -> String {
    match ms {
        0 => "-".into(),
        1..1_000 => format!("{ms}ms"),
        1_000..60_000 => format!("{}s", to_fixed(ms as f64 / 1000.0, 1)),
        _ => {
            let (hours, minutes, seconds) = (ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60);
            if hours > 0 {
                format!("{hours}:{minutes:02}:{seconds:02}")
            } else {
                format!("{minutes}:{seconds:02}")
            }
        }
    }
}

/// `formatTokenRate`, app.js:3904. The minus is U+2212.
pub fn token_rate(rate: f64) -> String {
    let sign = if rate > 0.0 {
        "+"
    } else if rate < 0.0 {
        "−"
    } else {
        ""
    };
    format!("{sign}{} Token/hr", token(rate.abs()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axis_counts_may_be_halves() {
        let shown = [0.0, 0.5, 2.0, 1400.0].map(count);
        assert_eq!(shown, ["0", "0.5", "2", "1,400"]);
    }
}
