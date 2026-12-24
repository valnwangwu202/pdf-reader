//! Text search over a page's extracted characters.
//!
//! Matching is done on a folded copy of the text (lower-cased, with every run of
//! white space collapsed to one space) so that a phrase is found even when it wraps
//! across lines. Each folded character remembers which original character it came from.

use crate::types::{PageText, Rect, SearchHit, SearchOptions};

fn fold(c: char, match_case: bool) -> char {
    if match_case {
        c
    } else {
        // One-to-one folding keeps the index mapping simple.
        c.to_lowercase().next().unwrap_or(c)
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

pub struct Needle {
    exact: Vec<char>,
    folded: Vec<char>,
    options: SearchOptions,
}

impl Needle {
    pub fn new(query: &str, options: SearchOptions) -> Self {
        let exact: Vec<char> = query
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .collect();
        let folded = exact.iter().map(|c| fold(*c, false)).collect();
        Needle {
            exact,
            folded,
            options,
        }
    }
    pub fn is_empty(&self) -> bool {
        self.exact.is_empty()
    }
}

/// A page's text prepared for searching. Kept per page so repeat searches are cheap.
pub struct SearchText {
    /// Original characters with white space collapsed.
    exact: Vec<char>,
    /// The same, lower-cased.
    folded: Vec<char>,
    /// For each collapsed character, the index of the original character.
    origin: Vec<u32>,
}

impl SearchText {
    pub fn new(text: &str) -> Self {
        let mut exact = Vec::new();
        let mut origin = Vec::new();
        let mut last_space = true;
        // Set after a line-end hyphen so the line break that follows joins the word.
        let mut joining = false;
        for (i, c) in text.chars().enumerate() {
            if c == '\u{2}' {
                // PDFium marks a hyphen that splits a word across lines with U+0002.
                // Dropping it and the line break lets "exam-\nple" match "example".
                joining = true;
            } else if c == '\u{AD}' {
                continue; // soft hyphen: invisible
            } else if c.is_whitespace() {
                if joining {
                    continue;
                }
                if !last_space {
                    exact.push(' ');
                    origin.push(i as u32);
                }
                last_space = true;
            } else {
                exact.push(c);
                origin.push(i as u32);
                last_space = false;
                joining = false;
            }
        }
        let folded = exact.iter().map(|c| fold(*c, false)).collect();
        SearchText {
            exact,
            folded,
            origin,
        }
    }

    /// Returns inclusive (first, last) original character indices for every match.
    pub fn find_all(&self, needle: &Needle) -> Vec<(u32, u32)> {
        let (hay, pat) = if needle.options.match_case {
            (&self.exact, &needle.exact)
        } else {
            (&self.folded, &needle.folded)
        };
        let mut out = Vec::new();
        if pat.is_empty() || pat.len() > hay.len() {
            return out;
        }
        let mut i = 0;
        while i + pat.len() <= hay.len() {
            if hay[i..i + pat.len()] == pat[..] {
                let end = i + pat.len();
                let whole = !needle.options.whole_word
                    || ((i == 0 || !is_word(hay[i - 1]) || !is_word(pat[0]))
                        && (end == hay.len()
                            || !is_word(hay[end])
                            || !is_word(pat[pat.len() - 1])));
                if whole {
                    out.push((self.origin[i], self.origin[end - 1]));
                    i = end;
                    continue;
                }
            }
            i += 1;
        }
        out
    }
}

/// Merges the boxes of characters `first..=last` into one rectangle per line.
pub fn line_rects(text: &PageText, first: usize, last: usize) -> Vec<Rect> {
    let mut rects: Vec<Rect> = Vec::new();
    for i in first..=last {
        let b = &text.boxes[i * 4..i * 4 + 4];
        let (x, y, w, h) = (b[0], b[1], b[2], b[3]);
        if w <= 0.0 && h <= 0.0 {
            continue;
        }
        match rects.last_mut() {
            // Same line if the boxes overlap vertically by at least half the smaller height.
            Some(r)
                if (r.y + r.h).min(y + h) - r.y.max(y) > 0.5 * r.h.min(h) && x + w >= r.x - r.h =>
            {
                let right = (r.x + r.w).max(x + w);
                let bottom = (r.y + r.h).max(y + h);
                r.x = r.x.min(x);
                r.y = r.y.min(y);
                r.w = right - r.x;
                r.h = bottom - r.y;
            }
            _ => rects.push(Rect { x, y, w, h }),
        }
    }
    rects
}

pub fn build_hits(page: u32, text: &PageText, ranges: &[(u32, u32)]) -> Vec<SearchHit> {
    const CONTEXT: usize = 40;
    let chars: Vec<char> = text.text.chars().collect();
    ranges
        .iter()
        .map(|&(first, last)| {
            let (first, last) = (first as usize, last as usize);
            let start = first.saturating_sub(CONTEXT);
            let end = (last + 1 + CONTEXT).min(chars.len());
            let clean = |s: &[char]| -> String {
                s.iter()
                    .filter(|c| **c != '\u{2}' && **c != '\r')
                    .map(|c| if c.is_whitespace() { ' ' } else { *c })
                    .collect()
            };
            let before = clean(&chars[start..first]);
            let matched = clean(&chars[first..=last]);
            let after = clean(&chars[last + 1..end]);
            let before = before.trim_start();
            let snippet = format!("{before}{matched}{}", after.trim_end());
            SearchHit {
                page,
                rects: line_rects(text, first, last),
                snippet_match: (before.len() as u32, (before.len() + matched.len()) as u32),
                snippet,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(text: &str, query: &str, options: SearchOptions) -> Vec<(u32, u32)> {
        SearchText::new(text).find_all(&Needle::new(query, options))
    }

    #[test]
    fn ignores_case_by_default() {
        assert_eq!(
            find("Hello World", "world", SearchOptions::default()),
            vec![(6, 10)]
        );
        let case = SearchOptions {
            match_case: true,
            ..Default::default()
        };
        assert!(find("Hello World", "world", case).is_empty());
        assert_eq!(find("Hello World", "World", case), vec![(6, 10)]);
    }

    #[test]
    fn matches_across_line_breaks_and_hyphenation() {
        assert_eq!(
            find(
                "annual\r\nreport",
                "annual report",
                SearchOptions::default()
            ),
            vec![(0, 13)]
        );
        assert_eq!(
            find(
                "an exam\u{2}\r\nple here",
                "example",
                SearchOptions::default()
            )
            .len(),
            1
        );
    }

    #[test]
    fn whole_word_respects_boundaries() {
        let whole = SearchOptions {
            whole_word: true,
            ..Default::default()
        };
        assert_eq!(
            find("cat concat cat.", "cat", whole),
            vec![(0, 2), (11, 13)]
        );
        assert_eq!(
            find("cat concat cat.", "cat", SearchOptions::default()).len(),
            3
        );
    }

    #[test]
    fn empty_and_oversized_queries_find_nothing() {
        assert!(Needle::new("   ", SearchOptions::default()).is_empty());
        assert!(find("ab", "abc", SearchOptions::default()).is_empty());
    }

    #[test]
    fn rects_split_per_line() {
        // "ab" on one line and "c" on the next.
        let text = PageText {
            text: "abc".into(),
            boxes: vec![
                10.0, 10.0, 5.0, 10.0, 15.0, 10.0, 5.0, 10.0, 10.0, 30.0, 5.0, 10.0,
            ],
        };
        let rects = line_rects(&text, 0, 2);
        assert_eq!(rects.len(), 2);
        assert_eq!(
            rects[0],
            Rect {
                x: 10.0,
                y: 10.0,
                w: 10.0,
                h: 10.0
            }
        );
    }
}
