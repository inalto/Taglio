//! Plain text from DXF strings: control codes and MTEXT formatting are removed.

/// Resolve `%%` codes and `\U+XXXX`. The second result tells whether formatting was dropped.
pub(super) fn single_line(s: &str) -> (String, bool) {
    let (mut out, mut lost) = (String::new(), false);
    let mut rest = s;
    while let Some(c) = rest.chars().next() {
        if let Some(r) = rest.strip_prefix("%%") {
            let mut it = r.chars();
            let k = it.next().map(|c| c.to_ascii_lowercase());
            let digits: String = r.chars().take(3).take_while(char::is_ascii_digit).collect();
            rest = it.as_str();
            match k {
                Some('d') => out.push('°'),
                Some('c') => out.push('Ø'),
                Some('p') => out.push('±'),
                Some('%') => out.push('%'),
                Some('u' | 'o' | 'k') => lost = true,
                _ if digits.len() == 3 => {
                    rest = &r[3..];
                    out.extend(digits.parse().ok().and_then(char::from_u32));
                }
                _ => {
                    out.push_str("%%");
                    rest = r;
                }
            }
        } else if let Some((c, r)) = unicode(rest) {
            out.push(c);
            rest = r;
        } else {
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    (out, lost)
}
fn unicode(s: &str) -> Option<(char, &str)> {
    let r = s.strip_prefix("\\U+")?;
    let hex = r.get(..4)?;
    Some((char::from_u32(u32::from_str_radix(hex, 16).ok()?)?, &r[4..]))
}
/// Text of an MTEXT string with line breaks. The second result tells whether formatting was dropped.
pub(super) fn multi_line(s: &str) -> (String, bool) {
    let (s, mut lost) = {
        // `%%` codes work in MTEXT too, but underline toggles do not.
        let mut out = String::new();
        let mut rest = s;
        while let Some(i) = rest.find("%%") {
            let tail = &rest[i + 2..];
            let sym = match tail.chars().next().map(|c| c.to_ascii_lowercase()) {
                Some('d') => "°",
                Some('c') => "Ø",
                Some('p') => "±",
                _ => {
                    out.push_str(&rest[..i + 2]);
                    rest = tail;
                    continue;
                }
            };
            out.push_str(&rest[..i]);
            out.push_str(sym);
            rest = &tail[1..];
        }
        out.push_str(rest);
        (out, false)
    };
    let mut out = String::new();
    let mut rest = s.as_str();
    while let Some(c) = rest.chars().next() {
        if let Some((c, r)) = unicode(rest) {
            out.push(c);
            rest = r;
            continue;
        }
        rest = &rest[c.len_utf8()..];
        match c {
            '{' | '}' => {}
            '^' => {
                // Caret notation for control characters: ^J is a line feed, ^I a tab.
                match rest.chars().next() {
                    Some('J') => out.push('\n'),
                    Some('I') => out.push(' '),
                    Some('M') => {}
                    Some(' ') => out.push('^'),
                    _ => {
                        out.push('^');
                        continue;
                    }
                }
                rest = &rest[1..];
            }
            '\\' => {
                let Some(k) = rest.chars().next() else { break };
                rest = &rest[k.len_utf8()..];
                match k {
                    'P' | 'X' => out.push('\n'),
                    'N' => out.push('\n'),
                    '~' => out.push(' '),
                    '\\' | '{' | '}' => out.push(k),
                    'L' | 'l' | 'O' | 'o' | 'K' | 'k' => lost = true,
                    'A' | 'C' | 'c' | 'F' | 'f' | 'H' | 'Q' | 'T' | 'W' | 'p' => {
                        // The argument ends at a semicolon.
                        rest = rest.find(';').map_or("", |i| &rest[i + 1..]);
                        lost = true;
                    }
                    'S' => {
                        let (stack, r) = rest.split_once(';').unwrap_or((rest, ""));
                        rest = r;
                        lost = true;
                        out.extend(stack.chars().filter(|c| *c != '\\').map(|c| if matches!(c, '^' | '#') { '/' } else { c }));
                    }
                    k => out.push(k),
                }
            }
            c => out.push(c),
        }
    }
    (out, lost)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn control_codes() {
        assert_eq!(single_line("%%c20 %%P0.1 90%%d 5%%% %%065 \\U+00E9"), ("Ø20 ±0.1 90° 5% A é".into(), false));
        assert_eq!(single_line("%%uon%%u %%"), ("on ".to_owned() + "%%", true));
        assert_eq!(single_line("%%é"), ("%%é".into(), false));
    }
    #[test]
    fn formatting_is_removed() {
        let (t, lost) = multi_line("{\\fArial|b1|i0;\\H2.5x;Big}\\Pnext\\~line \\C1;red \\S1/2; \\{x\\} %%d\\U+20AC^Jend");
        assert_eq!(t, "Big\nnext line red 1/2 {x} °€\nend");
        assert!(lost);
        assert_eq!(multi_line("\\"), (String::new(), false));
        assert_eq!(multi_line("\\Hé"), (String::new(), true));
    }
}
