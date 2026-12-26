//! JSON written back the way the C wrote it: strings, numbers and C's `%g`. The mods' JSON files are read by
//! [`strict_json`].

use std::fmt::Write as _;

/// `s` as a JSON string: `"` and `\` escaped, every other control character as `\u00XX` (the C's `put_string`).
#[must_use]
pub fn string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    push_string(&mut out, s);
    out
}

/// The same, onto `out`.
pub fn push_string(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// A number as the C wrote it (`tnumber`): a whole number under 2^53 as an integer (`-0` as `0`), else C's `%.17g`.
#[must_use]
pub fn number(v: f64) -> String {
    let v = if v == 0.0 { 0.0 } else { v };
    if v.fract() == 0.0 && v.abs() < 9_007_199_254_740_992.0 {
        return format!("{}", v as i64);
    }
    printf_g(v, 17)
}

/// C's `printf("%.<precision>g", v)` for a finite `v` (`%g` is precision 6): that many significant digits, trailing
/// zeros dropped, an exponent when it is below -4 or from the precision up. Messages say numbers this way, as the C's.
#[must_use]
pub fn printf_g(v: f64, precision: usize) -> String {
    if !v.is_finite() {
        return if v.is_nan() {
            "nan".into()
        } else if v > 0.0 {
            "inf".into()
        } else {
            "-inf".into()
        };
    }
    let precision = precision.max(1);
    let e = format!("{v:.prec$e}", prec = precision - 1); // "-1.2345678901234567e-5"
    let (mant, exp) = e.split_once('e').unwrap_or((&e, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let (sign, mant) = mant.strip_prefix('-').map_or(("", mant), |m| ("-", m));
    let digits: String = mant.chars().filter(char::is_ascii_digit).collect();
    let digits = digits.trim_end_matches('0');
    let digits = if digits.is_empty() { "0" } else { digits };
    if exp < -4 || exp >= precision as i32 {
        let (first, rest) = digits.split_at(1);
        let dot = if rest.is_empty() { String::new() } else { format!(".{rest}") };
        let es = if exp < 0 { '-' } else { '+' };
        return format!("{sign}{first}{dot}e{es}{:02}", exp.abs());
    }
    if exp < 0 {
        let zeros = "0".repeat((-exp - 1) as usize);
        return format!("{sign}0.{zeros}{digits}");
    }
    let point = exp as usize + 1;
    if digits.len() <= point {
        let zeros = "0".repeat(point - digits.len());
        format!("{sign}{digits}{zeros}")
    } else {
        format!("{sign}{}.{}", &digits[..point], &digits[point..])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_print_as_the_c_printed_them() {
        assert_eq!(number(-0.0), "0");
        assert_eq!(number(42.0), "42");
        assert_eq!(number(0.5), "0.5");
        assert_eq!(number(0.1), "0.10000000000000001");
        assert_eq!(number(1e300), "1.0000000000000001e+300");
        assert_eq!(number(1.5e-7), "1.4999999999999999e-07");
        assert_eq!(number(9_007_199_254_740_992.0), "9007199254740992");
        assert_eq!(printf_g(0.1, 6), "0.1");
        assert_eq!(printf_g(100.0, 6), "100");
        assert_eq!(printf_g(1_234_567.0, 6), "1.23457e+06");
        assert_eq!(printf_g(-0.0001, 6), "-0.0001");
        assert_eq!(string("a\"b\\\n"), "\"a\\\"b\\\\\\u000a\"");
    }
}
