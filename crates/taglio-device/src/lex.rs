//! Splitting G-code lines into words. Shared by the encoder's modal tracking, the console guard and
//! the simulator.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LexError {
    /// A number without a letter in front, or an unexpected character.
    ExpectedLetter,
    BadNumber,
}
/// Removes `( )` and `;` comments, the checksum and all blanks, and converts to upper case.
pub fn strip(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut paren = false;
    for c in line.chars() {
        match c {
            '(' => paren = true,
            ')' => paren = false,
            _ if paren => {}
            ';' | '*' => break,
            c if c.is_whitespace() => {}
            c => out.push(c.to_ascii_uppercase()),
        }
    }
    out
}
/// Letter and number pairs. Flags without a number, such as Marlin's `M3 I`, have the value NaN.
pub fn words(line: &str) -> Result<Vec<(char, f64)>, LexError> {
    let s = strip(line);
    let b = s.as_bytes();
    let (mut i, mut out) = (0, vec![]);
    while i < b.len() {
        if !b[i].is_ascii_uppercase() {
            return Err(LexError::ExpectedLetter);
        }
        let letter = b[i] as char;
        let start = i + 1;
        i = start;
        while i < b.len() && (b[i].is_ascii_digit() || matches!(b[i], b'.' | b'-' | b'+')) {
            i += 1;
        }
        let v: f64 = if start == i { f64::NAN } else { s[start..i].parse().map_err(|_| LexError::BadNumber)? };
        out.push((letter, v));
    }
    Ok(out)
}
/// True if `v` is the code `n`, for example 38.2.
pub fn is(v: f64, n: f64) -> bool {
    (v - n).abs() < 1e-6
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LineClass {
    /// Reads state only and is accepted while a program runs.
    Query,
    Other,
    Motion,
    /// Could switch the beam on.
    Beam,
}
/// Conservative classification: whatever is not understood counts as `Beam`.
pub fn classify(line: &str) -> LineClass {
    let t = strip(line);
    if t.is_empty() {
        return LineClass::Query;
    }
    if t.starts_with('$') || t.starts_with('[') {
        return match t.as_str() {
            "$G" => LineClass::Query,
            "$$" | "$#" | "$I" | "$N" | "$" | "$X" | "$C" => LineClass::Other,
            "$H" => LineClass::Motion,
            _ if t.starts_with("$J=") || t.starts_with("$H") => LineClass::Motion,
            // Start-up blocks run G-code at every power-up.
            _ if t.starts_with("$N") => LineClass::Beam,
            _ if t[1..].split_once('=').is_some_and(|(k, _)| k.chars().all(|c| c.is_ascii_digit())) => LineClass::Other,
            _ => LineClass::Beam,
        };
    }
    let Ok(w) = words(line) else { return LineClass::Beam };
    if w.iter().all(|&(l, v)| l == 'M' && [105.0, 114.0, 115.0, 27.0].iter().any(|&n| is(v, n))) {
        return LineClass::Query;
    }
    // Only these letters make sense without a number.
    if w.iter().any(|&(l, v)| v.is_nan() && !"IXYZ".contains(l)) {
        return LineClass::Beam;
    }
    let mut class = LineClass::Other;
    for (l, v) in w {
        let c = match l {
            'M' if [3.0, 4.0, 98.0, 24.0, 32.0, 42.0, 67.0, 68.0, 62.0, 64.0, 106.0].iter().any(|&n| is(v, n)) => LineClass::Beam,
            'S' if v != 0.0 => LineClass::Beam,
            'G' if [0.0, 1.0, 2.0, 3.0, 5.0, 28.0, 29.0, 30.0].iter().any(|&n| is(v.trunc(), n))
                || (38.0..39.0).contains(&v)
                || (81.0..90.0).contains(&v) =>
            {
                LineClass::Motion
            }
            // Axis words alone move in the active motion mode.
            'X' | 'Y' | 'Z' | 'A' | 'B' | 'C' => LineClass::Motion,
            _ => LineClass::Other,
        };
        class = class.max(c);
    }
    class
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn splits_and_classifies() {
        assert_eq!(words("g1 x-1.5 (a) Y2 ; c"), Ok(vec![('G', 1.0), ('X', -1.5), ('Y', 2.0)]));
        assert_eq!(words("1X"), Err(LexError::ExpectedLetter));
        assert_eq!(words("G1X--2"), Err(LexError::BadNumber));
        assert_eq!(classify("M114"), LineClass::Query);
        assert_eq!(classify("M3 S0"), LineClass::Beam);
        assert_eq!(classify("X10"), LineClass::Motion);
        assert_eq!(classify("$J=G91X1F100"), LineClass::Motion);
        assert_eq!(classify("$30=1000"), LineClass::Other);
        assert_eq!(classify("$N0=M3S9"), LineClass::Beam);
        assert_eq!(classify("garbage"), LineClass::Beam);
    }
}
