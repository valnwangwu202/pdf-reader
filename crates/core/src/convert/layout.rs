//! From characters on a page to lines, paragraphs, headings and lists.

use std::collections::HashMap;

use super::{Align, Block, Cell, Flow, Glyph, PageInput, Paragraph, Run, Table};
use crate::Rect;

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
    // Text inside ruled tables is set aside first; the rest flows as paragraphs.
    let mut tables_by_page: Vec<Vec<(f32, f32, Table)>> = Vec::new();
    let mut lines_by_page: Vec<Vec<Line>> = Vec::new();
    for page in pages {
        let (tables, rest) = tables_of(page);
        tables_by_page.push(tables);
        lines_by_page.push(lines_of(&rest));
    }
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
    let mut tables_by_page = tables_by_page.into_iter();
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
        for (y, x, mut table) in tables_by_page.next().unwrap_or_default() {
            table.indent = x - flow.margin_left;
            blocks.push((y, Block::Table(table)));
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
                    Block::Table(table) => table.page_break_before = !previous_full,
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

/// A grid of ruled lines: the edges of its columns and rows, in order.
#[derive(Debug, Clone, PartialEq)]
struct Grid {
    xs: Vec<f32>,
    ys: Vec<f32>,
    /// The lines ruled down the table, each as (x, from, to): where one is missing
    /// between two columns of a row, the cell there reaches across both.
    down: Vec<(f32, f32, f32)>,
}

impl Grid {
    /// Whether a line is ruled at the column edge `x` beside the row from `top` to `bottom`.
    fn divided(&self, x: f32, top: f32, bottom: f32) -> bool {
        let middle = (top + bottom) / 2.0;
        self.down.iter().any(|(at, from, to)| (at - x).abs() <= 2.5 && *from <= middle && *to >= middle)
    }
}

/// Values within `near` of each other become one, at their average.
fn merge_close(mut values: Vec<f32>, near: f32) -> Vec<f32> {
    values.sort_by(f32::total_cmp);
    let mut out: Vec<(f32, u32)> = Vec::new();
    for v in values {
        match out.last_mut() {
            Some((sum, n)) if v - *sum / *n as f32 <= near => {
                *sum += v;
                *n += 1;
            }
            _ => out.push((v, 1)),
        }
    }
    out.into_iter().map(|(sum, n)| sum / n as f32).collect()
}

/// Finds the tables ruled on a page: sets of lines across and lines down that meet.
fn grids(rules: &[Rect]) -> Vec<Grid> {
    const TOUCH: f32 = 2.5;
    // Lines across as (y, from, to); lines down as (x, from, to).
    let across: Vec<(f32, f32, f32)> = rules.iter().filter(|r| r.w > r.h).map(|r| (r.y + r.h / 2.0, r.x, r.x + r.w)).collect();
    let down: Vec<(f32, f32, f32)> = rules.iter().filter(|r| r.h >= r.w).map(|r| (r.x + r.w / 2.0, r.y, r.y + r.h)).collect();
    if across.len() < 2 || down.len() < 2 {
        return Vec::new();
    }
    // Lines that meet belong to one table. `group[i]` names the table of line i,
    // lines across first, then lines down.
    let total = across.len() + down.len();
    let mut group: Vec<usize> = (0..total).collect();
    fn root(group: &mut [usize], mut i: usize) -> usize {
        while group[i] != i {
            group[i] = group[group[i]];
            i = group[i];
        }
        i
    }
    for (i, (y, x0, x1)) in across.iter().enumerate() {
        for (j, (x, y0, y1)) in down.iter().enumerate() {
            if *x >= x0 - TOUCH && *x <= x1 + TOUCH && *y >= y0 - TOUCH && *y <= y1 + TOUCH {
                let (a, b) = (root(&mut group, i), root(&mut group, across.len() + j));
                group[a] = b;
            }
        }
    }
    #[derive(Default)]
    struct Members {
        xs: Vec<f32>,
        ys: Vec<f32>,
        down: Vec<(f32, f32, f32)>,
        lines_across: usize,
    }
    let mut members: HashMap<usize, Members> = HashMap::new();
    for i in 0..total {
        let entry = members.entry(root(&mut group, i)).or_default();
        if i < across.len() {
            let (y, x0, x1) = across[i];
            entry.ys.push(y);
            entry.lines_across += 1;
            // Many tables are ruled without sides: the ends of the lines across are
            // then the table's edges.
            entry.xs.extend([x0, x1]);
        } else {
            let (x, y0, y1) = down[i - across.len()];
            entry.xs.push(x);
            entry.ys.extend([y0, y1]);
            entry.down.push((x, y0, y1));
        }
    }
    let mut out: Vec<Grid> = members
        .into_values()
        .filter(|m| m.lines_across >= 2 && m.down.len() >= 2)
        .map(|m| Grid { xs: merge_close(m.xs, TOUCH), ys: merge_close(m.ys, TOUCH), down: m.down })
        // One box round some text is a frame, not a table.
        .filter(|g| g.xs.len() >= 2 && g.ys.len() >= 2 && (g.xs.len() - 1) * (g.ys.len() - 1) >= 2)
        .collect();
    // A line across that meets no line down, but runs exactly as wide as a table just
    // below or above it, rules off one more row of it: a heading cell across the top,
    // or a total across the foot.
    let mut loose: Vec<(f32, f32, f32)> = across
        .iter()
        .enumerate()
        .filter(|(_, (y, x0, x1))| !down.iter().any(|(x, y0, y1)| *x >= x0 - TOUCH && *x <= x1 + TOUCH && *y >= y0 - TOUCH && *y <= y1 + TOUCH))
        .map(|(_, line)| *line)
        .collect();
    loose.sort_by(|a, b| a.0.total_cmp(&b.0));
    for grid in &mut out {
        let (left, right) = (grid.xs[0], *grid.xs.last().unwrap());
        let fits = |x0: f32, x1: f32| (x0 - left).abs() <= TOUCH && (x1 - right).abs() <= TOUCH;
        // Upwards from the top, then downwards from the foot, a row at a time.
        for (y, x0, x1) in loose.iter().rev() {
            if fits(*x0, *x1) && *y < grid.ys[0] - TOUCH && grid.ys[0] - y <= 60.0 {
                grid.ys.insert(0, *y);
            }
        }
        for (y, x0, x1) in &loose {
            let foot = *grid.ys.last().unwrap();
            if fits(*x0, *x1) && *y > foot + TOUCH && y - foot <= 60.0 {
                grid.ys.push(*y);
            }
        }
    }
    out.sort_by(|a, b| a.ys[0].total_cmp(&b.ys[0]));
    out
}

/// The paragraphs of one table cell, from the characters that fall inside it.
fn cell_paragraphs(glyphs: &[Glyph], left: f32, right: f32) -> Vec<Paragraph> {
    let mut out: Vec<Paragraph> = Vec::new();
    let mut previous: Option<(f32, f32)> = None;
    for line in lines_of(glyphs) {
        if line.text().trim().is_empty() {
            continue;
        }
        let (gap_left, gap_right) = (line.x0 - left, right - line.x1);
        let align = if gap_left > 6.0 && (gap_left - gap_right).abs() < 3.0 {
            Align::Center
        } else if gap_left > 12.0 && gap_right < 6.0 {
            Align::Right
        } else {
            Align::Left
        };
        // A line that filled the cell's width and is closely followed was wrapped: the
        // next line is the same paragraph carrying on.
        let wrapped = previous.is_some_and(|(prev_right, prev_baseline)| right - prev_right < line.size * 3.0 && line.baseline - prev_baseline < line.size * 1.6);
        previous = Some((line.x1, line.baseline));
        match out.last_mut() {
            Some(open) if wrapped => join_runs(&mut open.runs, &line.runs),
            _ => out.push(Paragraph { runs: line.runs, align, ..Default::default() }),
        }
    }
    out
}

/// Splits a page into its ruled tables (each with its top and left edge on the page)
/// and the characters that are outside all of them.
fn tables_of(page: &PageInput) -> (Vec<(f32, f32, Table)>, Vec<Glyph>) {
    let grids = grids(&page.rules);
    if grids.is_empty() {
        return (Vec::new(), page.glyphs.clone());
    }
    // Which table and cell each character falls in, by the middle of its box.
    let place = |g: &Glyph| -> Option<(usize, usize, usize)> {
        let (x, y) = (g.x + g.w / 2.0, (g.top + g.bottom) / 2.0);
        grids.iter().enumerate().find_map(|(t, grid)| {
            let col = grid.xs.windows(2).position(|e| x >= e[0] && x < e[1])?;
            let row = grid.ys.windows(2).position(|e| y >= e[0] && y < e[1])?;
            Some((t, row, col))
        })
    };
    let mut cells: Vec<Vec<Vec<Vec<Glyph>>>> = grids.iter().map(|g| vec![vec![Vec::new(); g.xs.len() - 1]; g.ys.len() - 1]).collect();
    let mut rest = Vec::new();
    // An inferred space or line break has no box of its own: it goes where the
    // character before it went.
    let mut last: Option<(usize, usize, usize)> = None;
    for glyph in &page.glyphs {
        let at = if glyph.generated { last } else { place(glyph) };
        last = at;
        match at {
            Some((t, row, col)) => cells[t][row][col].push(glyph.clone()),
            None => rest.push(glyph.clone()),
        }
    }
    let tables = grids
        .iter()
        .zip(cells)
        .filter(|(_, rows)| rows.iter().flatten().any(|cell| cell.iter().any(|g| !g.ch.is_whitespace())))
        .map(|(grid, rows)| {
            let table = Table {
                indent: 0.0,
                columns: grid.xs.windows(2).map(|e| e[1] - e[0]).collect(),
                rows: rows
                    .into_iter()
                    .enumerate()
                    .map(|(r, row)| {
                        // Columns with no line ruled between them in this row are one cell.
                        let mut cells: Vec<Cell> = Vec::new();
                        let mut start = 0;
                        let mut glyphs: Vec<Glyph> = Vec::new();
                        for (col, more) in row.into_iter().enumerate() {
                            glyphs.extend(more);
                            let last = col + 2 == grid.xs.len();
                            if last || grid.divided(grid.xs[col + 1], grid.ys[r], grid.ys[r + 1]) {
                                cells.push(Cell { paragraphs: cell_paragraphs(&glyphs, grid.xs[start], grid.xs[col + 1]), span: col + 1 - start });
                                glyphs.clear();
                                start = col + 1;
                            }
                        }
                        cells
                    })
                    .collect(),
                row_heights: grid.ys.windows(2).map(|e| e[1] - e[0]).collect(),
                page_break_before: false,
            };
            (grid.ys[0], grid.xs[0], table)
        })
        .collect();
    (tables, rest)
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
pub(super) fn list_marker(text: &str) -> Option<usize> {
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
            ..Default::default()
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

    /// A ruled line across at `y`, or down at `x`, as the thin box it covers.
    fn across(y: f32, x0: f32, x1: f32) -> Rect {
        Rect { x: x0, y: y - 0.5, w: x1 - x0, h: 1.0 }
    }
    fn down(x: f32, y0: f32, y1: f32) -> Rect {
        Rect { x: x - 0.5, y: y0, w: 1.0, h: y1 - y0 }
    }
    /// Three columns (100, 220, 340, 460) and two rows (300, 320, 340).
    fn ruled() -> Vec<Rect> {
        let mut rules: Vec<Rect> = [300.0, 320.0, 340.0].iter().map(|y| across(*y, 100.0, 460.0)).collect();
        rules.extend([100.0, 220.0, 340.0, 460.0].iter().map(|x| down(*x, 300.0, 340.0)));
        rules
    }

    #[test]
    fn lines_that_meet_make_a_grid() {
        let found = grids(&ruled());
        assert_eq!(found.len(), 1);
        assert_eq!((&found[0].xs, &found[0].ys), (&vec![100.0, 220.0, 340.0, 460.0], &vec![300.0, 320.0, 340.0]));
        // A rule under a heading and a box round a note are not tables.
        assert!(grids(&[across(90.0, 100.0, 500.0)]).is_empty());
        let frame = vec![across(100.0, 50.0, 200.0), across(150.0, 50.0, 200.0), down(50.0, 100.0, 150.0), down(200.0, 100.0, 150.0)];
        assert!(grids(&frame).is_empty());
        // Two tables on one page stay two, top one first.
        let mut two = ruled();
        two.extend(ruled().into_iter().map(|r| Rect { y: r.y - 200.0, ..r }));
        let found = grids(&two);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].ys[0], 100.0);
    }

    #[test]
    fn text_inside_a_ruled_table_goes_into_its_cells() {
        let mut input = page(vec![
            line("Rent schedule", 100.0, 280.0, 10.0, true),
            line("Month", 104.0, 314.0, 10.0, true),
            line("Amount", 224.0, 314.0, 10.0, true),
            line("Paid", 344.0, 314.0, 10.0, true),
            line("January", 104.0, 334.0, 10.0, false),
            line("1,200.00", 296.0, 334.0, 10.0, false),
            line("After the table.", 100.0, 370.0, 10.0, false),
        ]);
        input.rules = ruled();
        let flow = analyse(&[input]);
        let kinds: Vec<&str> = flow.blocks.iter().map(|b| match b {
            Block::Paragraph(_) => "text",
            Block::Table(_) => "table",
            Block::Picture { .. } => "picture",
        }).collect();
        assert_eq!(kinds, ["text", "table", "text"], "the table sits between the lines around it");
        let Block::Table(table) = &flow.blocks[1] else { unreachable!() };
        assert_eq!(table.columns, vec![120.0, 120.0, 120.0]);
        assert_eq!(table.indent, 0.0, "it starts at the left margin");
        assert_eq!(table.row_heights, vec![20.0, 20.0]);
        assert!(table.rows.iter().flatten().all(|c| c.span == 1));
        let cell = |row: usize, col: usize| table.rows[row][col].text();
        assert_eq!((cell(0, 0), cell(0, 1), cell(0, 2)), ("Month".into(), "Amount".into(), "Paid".into()));
        assert_eq!((cell(1, 0), cell(1, 1), cell(1, 2)), ("January".into(), "1,200.00".into(), String::new()));
        assert!(table.rows[0][0].paragraphs[0].runs[0].bold && !table.rows[1][0].paragraphs[0].runs[0].bold);
        assert_eq!(paragraphs(&flow).iter().map(|p| p.text()).collect::<Vec<_>>(), ["Rent schedule", "After the table."]);
    }

    #[test]
    fn a_heading_cell_reaches_across_columns_and_sides_may_be_left_unruled() {
        // Three lines across from 100 to 460; lines down only inside, and only beside
        // the second row: the first row is one wide cell, and the table has no sides.
        let mut rules: Vec<Rect> = [300.0, 320.0, 340.0].iter().map(|y| across(*y, 100.0, 460.0)).collect();
        rules.extend([220.0, 340.0].iter().map(|x| down(*x, 320.0, 340.0)));
        let mut input = page(vec![
            line("Rent for the year", 230.0, 314.0, 10.0, true),
            line("January", 104.0, 334.0, 10.0, false),
            line("Paid", 344.0, 334.0, 10.0, false),
        ]);
        input.rules = rules;
        let flow = analyse(&[input]);
        let Some(Block::Table(table)) = flow.blocks.first() else { panic!("a table: {:?}", flow.blocks) };
        assert_eq!(table.columns, vec![120.0, 120.0, 120.0], "the ends of the lines across are its edges");
        assert_eq!(table.rows[0].iter().map(|c| (c.text(), c.span)).collect::<Vec<_>>(), [("Rent for the year".to_owned(), 3)]);
        assert_eq!(table.rows[1].iter().map(|c| (c.text(), c.span)).collect::<Vec<_>>(), [("January".to_owned(), 1), (String::new(), 1), ("Paid".to_owned(), 1)]);
    }

    #[test]
    fn a_cell_keeps_wrapped_lines_together_and_notes_how_text_is_set() {
        // A cell from 100 to 220: a line that fills it carries on below.
        let mut glyphs = line("aaaa bbbb cccc dddd eee", 102.0, 314.0, 10.0, false);
        glyphs.extend(line("ffff.", 102.0, 326.0, 10.0, false));
        let made = cell_paragraphs(&glyphs, 100.0, 220.0);
        assert_eq!(made.len(), 1);
        assert_eq!(made[0].text(), "aaaa bbbb cccc dddd eee ffff.");
        // Short lines one under another are separate, as in an address.
        let mut glyphs = line("Flat 2", 102.0, 314.0, 10.0, false);
        glyphs.extend(line("Dublin", 102.0, 326.0, 10.0, false));
        assert_eq!(cell_paragraphs(&glyphs, 100.0, 220.0).len(), 2);
        // Numbers set against the right edge, and a centred heading.
        assert_eq!(cell_paragraphs(&line("12.50", 192.0, 314.0, 10.0, false), 100.0, 220.0)[0].align, Align::Right);
        assert_eq!(cell_paragraphs(&line("Total", 147.5, 314.0, 10.0, false), 100.0, 220.0)[0].align, Align::Center);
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
