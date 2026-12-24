//! From characters on a page to lines, paragraphs, headings and lists.

use std::collections::HashMap;

use super::{Align, Block, Flow, Glyph, PageInput, Paragraph, Run};

/// One line of text as it appears on the page.
#[derive(Debug, Clone)]
struct Line {
    x0: f32,
    x1: f32,
    top: f32,
    bottom: f32,
    baseline: f32,
    /// The size most of the line is set in.
    size: f32,
    runs: Vec<Run>,
    /// Where the text carries on after each wide gap (a tab), from the page's left edge.
    tab_stops: Vec<f32>,
    /// The right edge of the column of text this line belongs to: as far as any line
    /// starting at about the same place reaches.
    column_right: f32,
}

impl Line {
    fn text(&self) -> String {
        self.runs.iter().map(|r| r.text.as_str()).collect()
    }
    fn all_bold(&self) -> bool {
        self.runs
            .iter()
            .filter(|r| !r.text.trim().is_empty())
            .all(|r| r.bold)
    }
}

/// Rebuilds the flow of a document from the characters of its pages.
pub fn analyse(pages: &[PageInput]) -> Flow {
    let mut lines_by_page: Vec<Vec<Line>> = pages.iter().map(|p| lines_of(&p.glyphs)).collect();
    drop_running_lines(pages, &mut lines_by_page);
    let repeated = repeated_pictures(pages);
    let (body_size, body_font) = body_style(&lines_by_page);

    // The text area is taken from all pages together, so a short last page does not skew it.
    let first = pages.first();
    let (page_width, page_height) = first.map_or((595.0, 842.0), |p| (p.width, p.height));
    let all = || lines_by_page.iter().flatten();
    let left = all().map(|l| l.x0).fold(f32::MAX, f32::min);
    let right = all().map(|l| l.x1).fold(f32::MIN, f32::max);
    let top = all().map(|l| l.top).fold(f32::MAX, f32::min);
    let bottom = all().map(|l| l.bottom).fold(f32::MIN, f32::max);
    let has_text = left < right;
    let clamp = |v: f32| v.clamp(28.0, 144.0);
    let mut flow = Flow {
        page_width,
        page_height,
        margin_left: if has_text { clamp(left) } else { 72.0 },
        margin_right: if has_text {
            clamp(page_width - right)
        } else {
            72.0
        },
        margin_top: if has_text { clamp(top) } else { 72.0 },
        margin_bottom: if has_text {
            clamp(page_height - bottom)
        } else {
            72.0
        },
        body_size,
        body_font,
        blocks: Vec::new(),
    };
    let heading_sizes = heading_sizes(&lines_by_page, body_size);

    // Whether the page before ran right down to the bottom margin. If it did, its text
    // simply flowed over, and a forced page break would only get in the way of editing.
    let mut previous_full = false;
    for (index, (page, lines)) in pages.iter().zip(&lines_by_page).enumerate() {
        let column = Column {
            left: flow.margin_left.min(left.max(0.0)),
            right: right.max(left + 1.0),
        };
        // A page set larger throughout (a cover, a summary page) is judged by its own
        // usual size, or all of it would pass for headings.
        let (page_body, _) = body_style(std::slice::from_ref(lines));
        let enough: usize = lines.iter().map(|l| l.text().chars().count()).sum();
        let local_body = if enough >= 200 {
            page_body.max(body_size)
        } else {
            body_size
        };
        let mut blocks: Vec<(f32, Block)> =
            paragraphs_of(lines, &column, local_body, &heading_sizes)
                .into_iter()
                .map(|(y, p)| (y, Block::Paragraph(p)))
                .collect();
        for picture in page
            .images
            .iter()
            .filter(|p| !repeated.contains(&picture_key(p)))
        {
            blocks.push((
                picture.y,
                Block::Picture {
                    picture: picture.clone(),
                    page_break_before: false,
                },
            ));
        }
        // Pictures slot in between the paragraphs by height on the page.
        blocks.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (i, (_, mut block)) in blocks.into_iter().enumerate() {
            if i == 0 && index > 0 {
                match &mut block {
                    Block::Paragraph(p) => {
                        // A paragraph cut in two by the page boundary is made whole again.
                        if previous_full && carries_on(flow.blocks.last(), p) {
                            if let Some(Block::Paragraph(open)) = flow.blocks.last_mut() {
                                join_runs(&mut open.runs, &p.runs);
                                if open.line_height == 0.0 {
                                    open.line_height = p.line_height;
                                }
                                if open.align == Align::Left && p.align == Align::Justify {
                                    open.align = Align::Justify;
                                }
                                continue;
                            }
                        }
                        p.page_break_before = !previous_full;
                        p.space_before = if previous_full { body_size * 0.6 } else { 0.0 };
                    }
                    Block::Picture {
                        page_break_before, ..
                    } => *page_break_before = !previous_full,
                }
            }
            flow.blocks.push(block);
        }
        let last_bottom = lines.iter().map(|l| l.bottom).fold(f32::MIN, f32::max);
        // "Full" also needs the text to reach the lower part of the sheet at all: in a
        // document of short pages, the lowest line anywhere proves nothing.
        previous_full = !lines.is_empty()
            && bottom - last_bottom < body_size * 3.0
            && last_bottom > page.height * 0.75;
    }
    flow
}

/// Whether the paragraph at the top of a page continues the one that ended the page before.
fn carries_on(open: Option<&Block>, next: &Paragraph) -> bool {
    let Some(Block::Paragraph(open)) = open else {
        return false;
    };
    if open.heading > 0 || next.heading > 0 || !open.tabs.is_empty() || !next.tabs.is_empty() {
        return false;
    }
    let (before, after) = (open.text(), next.text());
    let unfinished = !before.trim_end().ends_with(['.', '!', '?', ':', ';']);
    let lower = after.chars().next().is_some_and(char::is_lowercase);
    let same_size = match (open.runs.last(), next.runs.first()) {
        (Some(a), Some(b)) => (a.size - b.size).abs() < 0.6,
        _ => false,
    };
    same_size && (lower || (unfinished && list_marker(&after).is_none() && before.ends_with('-')))
}

/// Adds the runs of a following line (or half paragraph) to what has been gathered,
/// putting a word split by a hyphen back together.
fn join_runs(runs: &mut Vec<Run>, more: &[Run]) {
    if let (Some(last), Some(first)) = (runs.last_mut(), more.first()) {
        let next_lower = first.text.chars().next().is_some_and(char::is_lowercase);
        let before_hyphen = last.text.chars().rev().nth(1);
        if last.text.ends_with('-') && next_lower && before_hyphen.is_some_and(char::is_alphabetic)
        {
            last.text.pop();
        } else if !last.text.ends_with(' ') {
            last.text.push(' ');
        }
    }
    for run in more {
        match runs.last_mut() {
            Some(last)
                if last.bold == run.bold
                    && last.italic == run.italic
                    && (last.size - run.size).abs() < 0.3
                    && last.font == run.font
                    && last.color == run.color =>
            {
                last.text.push_str(&run.text)
            }
            _ => runs.push(run.clone()),
        }
    }
}

/// What makes two lines "the same" from page to page: their words with numbers
/// blanked (so "Page 3" matches "Page 4"), and roughly where they sit.
fn running_key(line: &Line) -> (String, i32) {
    let text: String = line
        .text()
        .chars()
        .map(|c| if c.is_ascii_digit() { '#' } else { c })
        .collect();
    (text, (line.baseline / 4.0).round() as i32)
}

/// Removes running headers and footers: lines in the top or bottom strip of the page
/// that come back on most pages, and bare page numbers. Left in, they would end up
/// stranded in the middle of the text once it reflows.
fn drop_running_lines(pages: &[PageInput], lines_by_page: &mut [Vec<Line>]) {
    let in_strip = |line: &Line, page: &PageInput| {
        line.bottom < page.height * 0.12 || line.top > page.height * 0.88
    };
    let mut seen: HashMap<(String, i32), usize> = HashMap::new();
    for (page, lines) in pages.iter().zip(lines_by_page.iter()) {
        let mut keys: Vec<_> = lines
            .iter()
            .filter(|l| in_strip(l, page))
            .map(running_key)
            .collect();
        keys.sort();
        keys.dedup();
        for key in keys {
            *seen.entry(key).or_default() += 1;
        }
    }
    let needed = (pages.len() / 2).max(3);
    for (page, lines) in pages.iter().zip(lines_by_page.iter_mut()) {
        lines.retain(|line| {
            if !in_strip(line, page) {
                return true;
            }
            let text = line.text();
            let page_number = pages.len() > 1
                && text.len() <= 12
                && text.chars().any(|c| c.is_ascii_digit())
                && {
                    let lower = text.to_ascii_lowercase();
                    lower
                        .trim_start_matches("page")
                        .trim()
                        .chars()
                        .all(|c| c.is_ascii_digit() || " -–/of".contains(c))
                };
            !(page_number || seen.get(&running_key(line)).is_some_and(|n| *n >= needed))
        });
    }
}

fn picture_key(p: &super::Picture) -> (i32, i32, i32, i32, usize) {
    (
        (p.x / 2.0).round() as i32,
        (p.y / 2.0).round() as i32,
        (p.w / 2.0).round() as i32,
        (p.h / 2.0).round() as i32,
        p.png.len(),
    )
}

/// Pictures that sit at the same spot on most pages: logos and other page furniture.
fn repeated_pictures(
    pages: &[PageInput],
) -> std::collections::HashSet<(i32, i32, i32, i32, usize)> {
    let mut seen: HashMap<_, usize> = HashMap::new();
    for page in pages {
        let mut keys: Vec<_> = page.images.iter().map(picture_key).collect();
        keys.sort();
        keys.dedup();
        for key in keys {
            *seen.entry(key).or_default() += 1;
        }
    }
    let needed = (pages.len() / 2).max(3);
    seen.into_iter()
        .filter(|(_, n)| *n >= needed)
        .map(|(key, _)| key)
        .collect()
}

struct Column {
    left: f32,
    right: f32,
}

// ---- lines ------------------------------------------------------------------------

fn same_style(run: &Run, g: &Glyph) -> bool {
    run.bold == g.bold
        && run.italic == g.italic
        && (run.size - g.size).abs() < 0.3
        && run.font == g.font
        && run.color == g.color
}

/// Groups characters, in the order the page gives them, into lines.
fn lines_of(glyphs: &[Glyph]) -> Vec<Line> {
    let mut lines: Vec<Line> = Vec::new();
    let mut current: Option<Line> = None;
    // Right edge and size of the last real character, to notice gaps and jumps.
    let mut last: Option<(f32, f32)> = None;
    let mut pending_space = false;

    let finish = |line: Option<Line>, lines: &mut Vec<Line>| {
        if let Some(mut line) = line {
            if let Some(last) = line.runs.last_mut() {
                last.text.truncate(last.text.trim_end().len());
            }
            line.runs.retain(|r| !r.text.is_empty());
            if !line.runs.is_empty() {
                line.size = dominant_size(&line.runs);
                lines.push(line);
            }
        }
    };

    for g in glyphs {
        if g.generated || g.ch.is_whitespace() || g.w <= 0.0 {
            if g.ch == '\n' || g.ch == '\r' {
                finish(current.take(), &mut lines);
                last = None;
                pending_space = false;
            } else if current.is_some() {
                pending_space = true;
            }
            continue;
        }
        if g.ch == '\u{FFFD}' || g.ch.is_control() {
            continue;
        }
        let breaks = match (&current, last) {
            (Some(line), Some((end, size))) => {
                let tall = size.max(g.size);
                // A different height on the page, or a jump back to the left, starts a new line.
                // Small shifts are superscripts and the like, and stay on the line.
                (g.baseline - line.baseline).abs() > tall * 0.45 || g.x < end - tall * 1.5
            }
            _ => false,
        };
        if breaks {
            finish(current.take(), &mut lines);
            last = None;
            pending_space = false;
        }
        let line = current.get_or_insert_with(|| Line {
            x0: g.x,
            x1: g.x + g.w,
            top: g.top,
            bottom: g.bottom,
            baseline: g.baseline,
            size: g.size,
            runs: Vec::new(),
            tab_stops: Vec::new(),
            column_right: 0.0,
        });
        // What separates this character from the one before: nothing, a space, or a wide
        // gap (columns of a table, a page number at the far end) which becomes a tab.
        let mut joiner = "";
        if let Some((end, size)) = last {
            let gap = g.x - end;
            if gap > size.max(g.size) * 1.25 {
                joiner = "\t";
                line.tab_stops.push(g.x);
            } else if pending_space || gap > size.max(g.size) * 0.28 {
                joiner = " ";
            }
        }
        pending_space = false;
        match line.runs.last_mut() {
            Some(run) if same_style(run, g) => {
                run.text.push_str(joiner);
                run.text.push(g.ch);
            }
            _ => {
                if let Some(run) = line.runs.last_mut() {
                    run.text.push_str(joiner);
                }
                line.runs.push(Run {
                    text: g.ch.to_string(),
                    size: g.size,
                    bold: g.bold,
                    italic: g.italic,
                    font: g.font.clone(),
                    color: g.color,
                });
            }
        }
        line.x0 = line.x0.min(g.x);
        line.x1 = line.x1.max(g.x + g.w);
        line.top = line.top.min(g.top);
        line.bottom = line.bottom.max(g.bottom);
        last = Some((g.x + g.w, g.size));
    }
    finish(current.take(), &mut lines);
    for i in 0..lines.len() {
        let (x0, reach) = (lines[i].x0, lines[i].size * 3.0);
        lines[i].column_right = lines
            .iter()
            .filter(|l| (l.x0 - x0).abs() < reach)
            .map(|l| l.x1)
            .fold(lines[i].x1, f32::max);
    }
    lines
}

fn dominant_size(runs: &[Run]) -> f32 {
    let mut counts: HashMap<i32, usize> = HashMap::new();
    for run in runs {
        *counts.entry((run.size * 2.0).round() as i32).or_default() += run.text.chars().count();
    }
    counts
        .into_iter()
        .max_by_key(|(size, n)| (*n, *size))
        .map_or(11.0, |(size, _)| size as f32 / 2.0)
}

/// The size and font most characters of the document are set in.
fn body_style(pages: &[Vec<Line>]) -> (f32, String) {
    let mut sizes: HashMap<i32, usize> = HashMap::new();
    let mut fonts: HashMap<&str, usize> = HashMap::new();
    for run in pages.iter().flatten().flat_map(|l| &l.runs) {
        let n = run.text.chars().count();
        *sizes.entry((run.size * 2.0).round() as i32).or_default() += n;
        *fonts.entry(run.font.as_str()).or_default() += n;
    }
    let size = sizes
        .into_iter()
        .max_by_key(|(size, n)| (*n, -*size))
        .map_or(11.0, |(size, _)| size as f32 / 2.0);
    let font = fonts
        .into_iter()
        .max_by_key(|(name, n)| (*n, *name))
        .map_or(String::new(), |(name, _)| name.to_owned());
    (size, font)
}

/// The sizes used for headings, largest first: anything clearly bigger than body text.
fn heading_sizes(pages: &[Vec<Line>], body: f32) -> Vec<f32> {
    let mut sizes: Vec<f32> = pages
        .iter()
        .flatten()
        .map(|l| l.size)
        .filter(|s| *s >= body * 1.15)
        .collect();
    sizes.sort_by(|a, b| b.total_cmp(a));
    sizes.dedup_by(|a, b| (*a - *b).abs() < 0.6);
    sizes
}

// ---- paragraphs -------------------------------------------------------------------

/// Whether a line opens a list item, and how many characters its marker takes.
fn list_marker(text: &str) -> Option<usize> {
    let mut chars = text.chars();
    let first = chars.next()?;
    let rest = &text[first.len_utf8()..];
    if "•◦▪■●○‣∙·✓➢→-–—*".contains(first) && rest.starts_with([' ', '\t'])
    {
        return Some(1);
    }
    // "1." "12)" "a." "(b)" "iv."
    let open = usize::from(first == '(');
    let body: String = text
        .chars()
        .skip(open)
        .take_while(|c| c.is_ascii_alphanumeric())
        .collect();
    if body.is_empty() || body.len() > 3 {
        return None;
    }
    let numeric = body.chars().all(|c| c.is_ascii_digit());
    let lettered = body.len() == 1 || body.chars().all(|c| "ivxIVX".contains(c));
    if !numeric && !lettered {
        return None;
    }
    let after: Vec<char> = text
        .chars()
        .skip(open + body.chars().count())
        .take(2)
        .collect();
    let closes = matches!(after.first(), Some('.' | ')'));
    let spaced = matches!(after.get(1), Some(' ' | '\t'));
    (closes && spaced && (open == 0 || after[0] == ')')).then_some(open + body.chars().count() + 1)
}

fn heading_level(line: &Line, body: f32, sizes: &[f32]) -> u8 {
    if line.size >= body * 1.15 {
        let rank = sizes
            .iter()
            .position(|s| (s - line.size).abs() < 0.6)
            .unwrap_or(0);
        return (rank as u8 + 1).min(3);
    }
    0
}

fn paragraphs_of(
    lines: &[Line],
    column: &Column,
    body: f32,
    sizes: &[f32],
) -> Vec<(f32, Paragraph)> {
    let mut out: Vec<(f32, Paragraph)> = Vec::new();
    let mut group: Vec<&Line> = Vec::new();
    let mut previous_bottom: Option<f32> = None;

    let flush = |group: &mut Vec<&Line>,
                 previous_bottom: &mut Option<f32>,
                 out: &mut Vec<(f32, Paragraph)>| {
        if group.is_empty() {
            return;
        }
        let top = group[0].top;
        let mut paragraph = build(group, column, body, sizes);
        if let Some(prev) = *previous_bottom {
            // Space above, beyond what normal line spacing already gives.
            paragraph.space_before = (top - prev - group[0].size * 0.25).clamp(0.0, 48.0);
        }
        *previous_bottom = Some(group.last().unwrap().bottom);
        out.push((top, paragraph));
        group.clear();
    };

    for line in lines {
        let joins = match group.last() {
            None => false,
            Some(prev) => continues(&group, prev, line, column, body, sizes),
        };
        if !joins {
            flush(&mut group, &mut previous_bottom, &mut out);
        }
        group.push(line);
    }
    flush(&mut group, &mut previous_bottom, &mut out);
    out
}

/// Whether `line` carries on the paragraph that `group` (ending in `prev`) has built so far.
fn continues(
    group: &[&Line],
    prev: &Line,
    line: &Line,
    column: &Column,
    body: f32,
    sizes: &[f32],
) -> bool {
    let size = prev.size.max(line.size);
    if (prev.size - line.size).abs() > 0.6 {
        return false;
    }
    // Below the previous line, at a normal distance.
    let step = line.baseline - prev.baseline;
    if step <= size * 0.5 || step > size * 1.75 {
        return false;
    }
    // The spacing inside a paragraph is even.
    if group.len() >= 2 {
        let usual = prev.baseline - group[group.len() - 2].baseline;
        if (step - usual).abs() > size * 0.25 {
            return false;
        }
    }
    if list_marker(&line.text()).is_some() {
        return false;
    }
    let heading = heading_level(prev, body, sizes) > 0;
    if !heading && prev.all_bold() != line.all_bold() && group.len() == 1 && prev.all_bold() {
        // A bold line on its own above ordinary text is a small heading.
        return false;
    }
    let width = column.right - column.left;
    let centred = |l: &Line| {
        ((l.x0 + l.x1) / 2.0 - (column.left + column.right) / 2.0).abs() < 2.0
            && l.x0 - column.left > width * 0.05
    };
    if centred(prev) && centred(line) {
        return true;
    }
    // Two lines sharing a middle but not a left edge are centred on each other (a title
    // over two lines), wherever they sit on the page.
    let middle = |l: &Line| (l.x0 + l.x1) / 2.0;
    if (middle(prev) - middle(line)).abs() < size * 0.5
        && (prev.x0 - line.x0).abs() > size
        && group
            .iter()
            .all(|l| (middle(l) - middle(line)).abs() < size * 0.5)
    {
        return true;
    }
    // A tab-separated line (a table row, a contents entry) stands alone.
    if prev.text().contains('\t') || line.text().contains('\t') {
        return false;
    }
    // The left edge lines up with the body of the paragraph (its first line may be
    // indented, or hang out to the left as in a list).
    let body_left = if group.len() >= 2 {
        group[1].x0
    } else {
        line.x0
    };
    if (line.x0 - body_left).abs() > size * 0.5 {
        return false;
    }
    if group.len() == 1 {
        let shift = (prev.x0 - line.x0).abs();
        let is_list = list_marker(&prev.text()).is_some();
        if shift > size * 0.5 && !(shift < size * 4.0 || is_list) {
            return false;
        }
    }
    // In ragged text, a line that ends a sentence before the margin and is followed by
    // a fresh capital is taken as the end of the paragraph.
    let prev_text = prev.text();
    let ends_sentence = prev_text.ends_with(['.', '!', '?', ':']);
    let starts_fresh = line
        .text()
        .chars()
        .next()
        .is_some_and(|c| c.is_uppercase() || c.is_ascii_digit());
    if ends_sentence
        && starts_fresh
        && prev.column_right.max(line.column_right) - prev.x1 > size * 0.6
        && !heading
    {
        return false;
    }
    // A line that stops well short of the right edge ended its paragraph, unless the
    // next word really would not have fitted.
    let first_word: f32 = line
        .text()
        .split([' ', '\t'])
        .next()
        .map_or(0.0, |w| w.chars().count() as f32)
        * size
        * 0.5;
    let right = prev.column_right.max(line.column_right).min(column.right);
    if prev.x1 + first_word + size * 0.3 < right && !heading {
        return false;
    }
    true
}

fn build(lines: &[&Line], column: &Column, body: f32, sizes: &[f32]) -> Paragraph {
    let first = lines[0];
    let heading = heading_level(first, body, sizes);
    let width = (column.right - column.left).max(1.0);

    let mut runs: Vec<Run> = Vec::new();
    for line in lines {
        join_runs(&mut runs, &line.runs);
    }
    let tabbed = lines.len() == 1 && !first.tab_stops.is_empty();

    // Alignment, judged from how the lines sit between the margins.
    let slack_left = |l: &Line| l.x0 - column.left;
    let slack_right = |l: &Line| column.right - l.x1;
    let tol = 2.5;
    let middle = |l: &Line| (l.x0 + l.x1) / 2.0;
    let share_middle = lines.len() >= 2
        && lines
            .iter()
            .all(|l| (middle(l) - middle(first)).abs() < first.size * 0.5)
        && lines.iter().any(|l| (l.x0 - first.x0).abs() > first.size);
    let centred = share_middle
        || lines.iter().all(|l| {
            (slack_left(l) - slack_right(l)).abs() < tol * 2.0 && slack_left(l) > width * 0.05
        });
    let flush_right = lines
        .iter()
        .all(|l| slack_right(l) < tol && slack_left(l) > width * 0.25);
    let full = |l: &&Line| slack_right(l) < tol;
    let justified = lines.len() >= 3 && lines[..lines.len() - 1].iter().all(|l| full(&l)) && {
        let lefts: Vec<f32> = lines[1..].iter().map(|l| l.x0).collect();
        lefts.iter().all(|x| (x - lefts[0]).abs() < tol)
    };
    let align = if tabbed {
        // Columns are placed by their tab stops, measured from the left.
        Align::Left
    } else if centred {
        Align::Center
    } else if flush_right {
        Align::Right
    } else if justified {
        Align::Justify
    } else {
        Align::Left
    };

    let (mut indent, mut first_line) = (0.0, 0.0);
    if matches!(align, Align::Left | Align::Justify) {
        let body_left = if lines.len() >= 2 {
            lines[1..].iter().map(|l| l.x0).fold(f32::MAX, f32::min)
        } else {
            first.x0
        };
        indent = (body_left - column.left).max(0.0);
        first_line = first.x0 - body_left;
        if lines.len() == 1 && heading == 0 && !tabbed {
            if let Some(marker) = list_marker(&first.text()) {
                // A one-line list item: hang the marker so a later edit wraps neatly.
                let hang = (marker as f32 + 1.0) * first.size * 0.5;
                indent += hang;
                first_line = -hang;
            }
        }
        if indent < 1.5 {
            indent = 0.0;
        }
        if first_line.abs() < 1.5 {
            first_line = 0.0;
        }
    }
    let line_height = if lines.len() >= 2 {
        (lines.last().unwrap().baseline - first.baseline) / (lines.len() - 1) as f32
    } else {
        0.0
    };
    let tabs = if tabbed {
        first
            .tab_stops
            .iter()
            .map(|x| (x - column.left).max(0.0))
            .collect()
    } else {
        Vec::new()
    };
    Paragraph {
        runs,
        heading,
        align,
        indent,
        first_line,
        space_before: 0.0,
        line_height,
        page_break_before: false,
        tabs,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::PageInput;

    /// Lays out a string as a line of characters, each half its size wide.
    fn line(text: &str, x: f32, baseline: f32, size: f32, bold: bool) -> Vec<Glyph> {
        let mut out = Vec::new();
        let mut at = x;
        for ch in text.chars() {
            let w = size * 0.5;
            out.push(Glyph {
                ch,
                x: at,
                w: if ch == ' ' { 0.0 } else { w },
                top: baseline - size * 0.8,
                bottom: baseline + size * 0.2,
                baseline,
                size,
                bold,
                italic: false,
                font: "Helvetica".into(),
                color: [0, 0, 0],
                generated: ch == ' ',
            });
            at += w;
        }
        out.push(Glyph {
            ch: '\n',
            generated: true,
            w: 0.0,
            ..out[0].clone()
        });
        out
    }

    fn page(lines: Vec<Vec<Glyph>>) -> PageInput {
        PageInput {
            width: 600.0,
            height: 800.0,
            glyphs: lines.into_iter().flatten().collect(),
            images: Vec::new(),
        }
    }

    fn paragraphs(flow: &Flow) -> Vec<&Paragraph> {
        flow.blocks
            .iter()
            .filter_map(|b| {
                if let Block::Paragraph(p) = b {
                    Some(p)
                } else {
                    None
                }
            })
            .collect()
    }

    // 80 characters at size 10 is 400 points: a full line from x = 100 to x = 500.
    const FULL: &str =
        "aaaa bbbb cccc dddd eeee ffff gggg hhhh iiii jjjj kkkk llll mmmm nnnn oooo pppp.";

    #[test]
    fn joins_wrapped_lines_into_one_paragraph() {
        let flow = analyse(&[page(vec![
            line(FULL, 100.0, 100.0, 10.0, false),
            line(FULL, 100.0, 112.0, 10.0, false),
            line("the end.", 100.0, 124.0, 10.0, false),
            line(FULL, 100.0, 148.0, 10.0, false),
            line("second paragraph ends.", 100.0, 160.0, 10.0, false),
        ])]);
        let ps = paragraphs(&flow);
        assert_eq!(ps.len(), 2, "{ps:#?}");
        assert_eq!(ps[0].text(), format!("{FULL} {FULL} the end."));
        assert_eq!(ps[0].align, Align::Justify);
        assert!((ps[0].line_height - 12.0).abs() < 0.01);
        assert!(ps[1].space_before > 8.0);
        assert_eq!(flow.body_size, 10.0);
        assert_eq!(flow.margin_left, 100.0);
    }

    #[test]
    fn a_short_line_ends_its_paragraph() {
        let flow = analyse(&[page(vec![
            line(FULL, 100.0, 100.0, 10.0, false),
            line("short.", 100.0, 112.0, 10.0, false),
            line("Another one starts here.", 100.0, 124.0, 10.0, false),
        ])]);
        let ps = paragraphs(&flow);
        assert_eq!(ps.len(), 2);
        assert_eq!(ps[1].text(), "Another one starts here.");
    }

    #[test]
    fn bigger_text_becomes_headings_by_rank() {
        let flow = analyse(&[page(vec![
            line("Title", 100.0, 80.0, 24.0, false),
            line("Section", 100.0, 120.0, 16.0, true),
            line(FULL, 100.0, 150.0, 10.0, false),
            line("body ends.", 100.0, 162.0, 10.0, false),
        ])]);
        let ps = paragraphs(&flow);
        assert_eq!(
            ps.iter().map(|p| p.heading).collect::<Vec<_>>(),
            vec![1, 2, 0]
        );
        assert!(ps[1].runs[0].bold);
    }

    #[test]
    fn keeps_bold_and_italic_runs_apart() {
        let mut glyphs = line("plain ", 100.0, 100.0, 10.0, false);
        glyphs.pop();
        let mut bold = line("bold", 130.0, 100.0, 10.0, true);
        glyphs.append(&mut bold);
        let flow = analyse(&[page(vec![glyphs])]);
        let p = paragraphs(&flow)[0].clone();
        assert_eq!(p.runs.len(), 2);
        assert_eq!((p.runs[0].text.as_str(), p.runs[0].bold), ("plain ", false));
        assert_eq!((p.runs[1].text.as_str(), p.runs[1].bold), ("bold", true));
    }

    #[test]
    fn rejoins_a_word_split_by_a_hyphen() {
        let first =
            "aaaa bbbb cccc dddd eeee ffff gggg hhhh iiii jjjj kkkk llll mmmm nnnn oooo conti-";
        let flow = analyse(&[page(vec![
            line(first, 100.0, 100.0, 10.0, false),
            line("nues here.", 100.0, 112.0, 10.0, false),
        ])]);
        assert!(paragraphs(&flow)[0]
            .text()
            .ends_with("oooo continues here."));
    }

    #[test]
    fn list_items_stay_separate_and_hang() {
        let flow = analyse(&[page(vec![
            line(FULL, 100.0, 100.0, 10.0, false),
            line("• first item", 110.0, 124.0, 10.0, false),
            line("• second item", 110.0, 136.0, 10.0, false),
            line("1. numbered", 110.0, 148.0, 10.0, false),
        ])]);
        let ps = paragraphs(&flow);
        assert_eq!(ps.len(), 4);
        assert!(ps[1].first_line < 0.0 && ps[1].indent > 10.0);
        assert_eq!(list_marker("1. numbered"), Some(2));
        assert_eq!(list_marker("(a) lettered"), Some(3));
        assert_eq!(list_marker("2024 was a year"), None);
        assert_eq!(list_marker("A sentence."), None);
        assert_eq!(list_marker("- dash item"), Some(1));
    }

    #[test]
    fn spots_centred_and_right_aligned_text() {
        let flow = analyse(&[page(vec![
            line(FULL, 100.0, 100.0, 10.0, false),
            line("centred", 282.5, 130.0, 10.0, false),
            line("to the right", 440.0, 160.0, 10.0, false),
        ])]);
        let ps = paragraphs(&flow);
        assert_eq!(
            ps.iter().map(|p| p.align).collect::<Vec<_>>(),
            vec![Align::Left, Align::Center, Align::Right]
        );
    }

    #[test]
    fn wide_gaps_become_tabs_and_pages_break() {
        let mut row = line("Item", 100.0, 100.0, 10.0, false);
        row.pop();
        row.append(&mut line("12.50", 400.0, 100.0, 10.0, false));
        // The first page stops near its top, so the second starts on a fresh page.
        let flow = analyse(&[
            page(vec![row]),
            page(vec![
                line("Next page", 100.0, 100.0, 10.0, false),
                line("Low down.", 100.0, 700.0, 10.0, false),
            ]),
        ]);
        let ps = paragraphs(&flow);
        assert_eq!(ps[0].text(), "Item\t12.50");
        assert_eq!(ps[0].tabs, vec![300.0], "the second column keeps its place");
        assert_eq!(ps[0].align, Align::Left);
        assert!(!ps[0].page_break_before);
        assert!(ps[1].page_break_before);
    }

    #[test]
    fn a_paragraph_cut_by_the_page_boundary_is_made_whole() {
        let cut =
            "aaaa bbbb cccc dddd eeee ffff gggg hhhh iiii jjjj kkkk llll mmmm nnnn oooo pppp qq";
        let flow = analyse(&[
            page(vec![
                line("Top of page one.", 100.0, 100.0, 10.0, false),
                line(FULL, 100.0, 688.0, 10.0, false),
                line(cut, 100.0, 700.0, 10.0, false),
            ]),
            page(vec![
                line("and it carries on here.", 100.0, 100.0, 10.0, false),
                line("Last line.", 100.0, 700.0, 10.0, false),
            ]),
        ]);
        let ps = paragraphs(&flow);
        assert_eq!(ps.len(), 3, "{ps:#?}");
        assert!(ps[1].text().ends_with("pppp qq and it carries on here."));
        assert!(
            ps.iter().all(|p| !p.page_break_before),
            "a full page flows on without a forced break"
        );
    }

    #[test]
    fn running_headers_footers_and_page_numbers_are_left_out() {
        let pages: Vec<PageInput> = (1..=4)
            .map(|n| {
                page(vec![
                    line("Quarterly report", 100.0, 40.0, 9.0, false),
                    line(
                        &format!("Body of page {n} goes here."),
                        100.0,
                        300.0,
                        10.0,
                        false,
                    ),
                    line(&format!("Page {n} of 4"), 280.0, 770.0, 9.0, false),
                ])
            })
            .collect();
        let flow = analyse(&pages);
        let texts: Vec<String> = paragraphs(&flow).iter().map(|p| p.text()).collect();
        assert_eq!(texts.len(), 4, "{texts:?}");
        assert!(texts.iter().all(|t| t.starts_with("Body of page")));
    }

    #[test]
    fn short_lines_stay_apart_even_in_a_narrow_block() {
        // An address block: nothing reaches the right margin, yet each line is its own.
        let flow = analyse(&[page(vec![
            line(FULL, 100.0, 60.0, 10.0, false),
            line("Mohammad Chuttur", 100.0, 100.0, 10.0, false),
            line("Indiana University, USA", 100.0, 112.0, 10.0, false),
        ])]);
        assert_eq!(paragraphs(&flow).len(), 3);
    }

    #[test]
    fn an_empty_document_gives_an_empty_flow() {
        let flow = analyse(&[PageInput {
            width: 600.0,
            height: 800.0,
            ..Default::default()
        }]);
        assert!(flow.blocks.is_empty());
        assert_eq!(flow.margin_left, 72.0);
    }
}
