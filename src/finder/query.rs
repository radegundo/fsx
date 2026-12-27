//! Byte ranges always refer to the original UTF-8, not the folded copy.
use crate::fsx_func::escaped;
use std::{borrow::Cow, ops::Range};

pub(super) struct Query {
    pub text: bool,
    exact: bool,
    needle: String,
}

fn lower(s: &str) -> String {
    if s.is_ascii() {
        s.to_ascii_lowercase()
    } else {
        s.chars().flat_map(char::to_lowercase).collect()
    }
}

impl Query {
    pub fn new(input: &str, text: bool, exact: bool) -> Self {
        Self {
            text,
            exact,
            needle: if exact {
                input.to_owned()
            } else {
                lower(input)
            },
        }
    }

    pub fn find(&self, input: &str) -> Option<Range<usize>> {
        let folded = if self.exact {
            Cow::Borrowed(input)
        } else {
            Cow::Owned(lower(input))
        };
        let range = if !self.text && self.needle.contains('*') {
            wildcard(&folded, &self.needle)?
        } else {
            let start = folded.find(&self.needle)?;
            start..start + self.needle.len()
        };
        if self.exact || input.is_ascii() {
            return Some(range);
        }
        // A lowercase expansion (e.g. İ) may change length or split a scalar.
        let mut offset = 0;
        let mut start = 0;
        for (i, ch) in input.char_indices() {
            if offset <= range.start {
                start = i;
            }
            offset += ch.to_lowercase().map(char::len_utf8).sum::<usize>();
            if offset >= range.end {
                return Some(start..i + ch.len_utf8());
            }
        }
        None
    }
}

// With '*' match the entire basename. Reserve the suffix before consuming
// intermediate pieces to avoid exponential backtracking on repeated stars.
fn wildcard(input: &str, pattern: &str) -> Option<Range<usize>> {
    let mut parts = pattern.split('*');
    let head = parts.next()?;
    let tail = parts.next_back()?;
    let mut rest = input.strip_prefix(head)?.strip_suffix(tail)?;
    let mut start = (!head.is_empty()).then_some(0);
    let mut end = head.len();
    for piece in parts.filter(|p| !p.is_empty()) {
        let (_, after) = rest.split_once(piece)?;
        rest = after;
        end = input.len() - rest.len() - tail.len();
        start.get_or_insert(end - piece.len());
    }
    if !tail.is_empty() {
        start.get_or_insert(input.len() - tail.len());
        end = input.len();
    }
    Some(start.map_or(0..input.len(), |i| i..end))
}

pub(super) fn highlight(input: &str, range: Range<usize>, snippet: bool) -> [String; 3] {
    let (mut before, mut after) = (&input[..range.start], &input[range.end..]);
    let mut left = "";
    let mut right = "";
    if snippet {
        if let Some((i, _)) = before.char_indices().rev().nth(24) {
            before = &before[i..];
            left = "…";
        }
        if let Some((i, _)) = after.char_indices().nth(56) {
            after = &after[..i];
            right = "…";
        }
    }
    [
        format!("{left}{}", escaped(before.as_ref())),
        escaped(input[range].as_ref()),
        format!("{}{right}", escaped(after.as_ref())),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcard_boundaries() {
        for (p, yes) in [
            ("*.txt", true),
            ("a**c.*t", true),
            ("a*abc.txt", false),
            ("*c", false),
            ("*", true),
            ("*b*c*", true),
            ("*b*b*", false),
        ] {
            assert_eq!(
                Query::new(p, false, false).find("Abc.txt").is_some(),
                yes,
                "{p}"
            );
        }
        assert!(Query::new("*.txt", true, false).find("abc.txt").is_none());
    }

    #[test]
    fn original_byte_offsets() {
        let input = "İ♥KΣé";
        for (p, expected) in [("kσ", "KΣ"), ("i", "İ"), ("\u{307}", "İ"), ("É", "é")] {
            assert_eq!(
                &input[Query::new(p, true, false).find(input).unwrap()],
                expected
            );
        }
    }
}
