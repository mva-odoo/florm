//! Soft wrap ("retour à la ligne automatique"): a line longer than the editor is shown on several
//! rows, cut after a space when there is one, its continuation rows indented like the line.
//! Only the display changes: the buffer keeps its lines.

use crate::document::Document;
use ropey::Rope;

/// How one long line is cut.
#[derive(Clone, Debug, PartialEq)]
pub struct Wrap {
    /// Visual column (tabs expanded) where each row after the first starts.
    pub starts: Vec<usize>,
    /// The char of the line where each of these rows starts: drawn from there, not from the start
    /// of the line (a minified line of millions of chars has thousands of rows).
    pub chars: Vec<usize>,
    /// Columns of indentation in front of the continuation rows.
    pub indent: usize,
}

impl Wrap {
    /// (row of the line, column on that row) of visual column `v`.
    pub fn place(&self, v: usize) -> (usize, usize) {
        let k = self.starts.partition_point(|s| *s <= v);
        if k == 0 {
            (0, v)
        } else {
            (k, v - self.starts[k - 1] + self.indent)
        }
    }

    /// Visual column shown at column `x` of row `k` (past the end of a row: its last column).
    pub fn unplace(&self, k: usize, x: usize) -> usize {
        let k = k.min(self.starts.len());
        let (start, x) = if k == 0 { (0, x) } else { (self.starts[k - 1], x.saturating_sub(self.indent)) };
        match self.starts.get(k) {
            Some(&next) => (start + x).min(next.saturating_sub(1).max(start)),
            None => start + x,
        }
    }

    /// Columns taken on the screen by row `k`, its indentation included (not the last row).
    fn row_width(&self, k: usize) -> usize {
        let (start, end) = self.row_span(k);
        end.saturating_sub(start) + if k > 0 { self.indent } else { 0 }
    }

    /// (char of the line, visual column) where row `k` starts.
    pub fn row_start(&self, k: usize) -> (usize, usize) {
        if k == 0 {
            (0, 0)
        } else {
            (self.chars[k - 1], self.starts[k - 1])
        }
    }

    /// (first visual column, end) of row `k`.
    pub fn row_span(&self, k: usize) -> (usize, usize) {
        let start = if k == 0 { 0 } else { self.starts[k - 1] };
        (start, self.starts.get(k).copied().unwrap_or(usize::MAX))
    }
}

/// The long lines of a document cut for a width, kept until the text or the width changes.
#[derive(Clone, Debug, Default)]
pub struct Wraps {
    key: (u64, usize, usize),
    /// (line, how it is cut), sorted by line; the lines that fit are not there.
    lines: Vec<(usize, Wrap)>,
    /// The text they were cut for: after an edit, only the lines that differ are cut again.
    rope: Option<Rope>,
}

impl Wraps {
    /// No line is cut (the soft wrap is off, or every line fits).
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn of(&self, l: usize) -> Option<&Wrap> {
        self.lines.binary_search_by_key(&l, |(n, _)| *n).ok().map(|i| &self.lines[i].1)
    }

    /// Rows of line `l` on the screen.
    pub fn rows(&self, l: usize) -> usize {
        self.of(l).map_or(1, |w| w.starts.len() + 1)
    }

    /// (line, rows added under it) of each cut line, for the row map.
    pub fn extra_rows(&self) -> Vec<(usize, usize)> {
        self.lines.iter().map(|(l, w)| (*l, w.starts.len())).collect()
    }

    /// (row of the line, column on that row) of visual column `v` of line `l`.
    pub fn place(&self, l: usize, v: usize) -> (usize, usize) {
        self.of(l).map_or((0, v), |w| w.place(v))
    }

    /// The pieces of visual columns `v0..v1` of line `l`, one per row: (row, first column on the
    /// row, end column). A span ending where a row starts ends at the end of the row before.
    pub fn spans(&self, l: usize, v0: usize, v1: usize) -> Vec<(usize, usize, usize)> {
        let Some(w) = self.of(l) else { return vec![(0, v0, v1)] };
        let (k0, x0) = w.place(v0);
        let (mut k1, mut x1) = w.place(v1);
        if v1 > v0 && k1 > k0 && x1 == w.indent && w.starts.get(k1 - 1) == Some(&v1) {
            k1 -= 1;
            x1 = w.row_width(k1);
        }
        (k0..=k1).map(|k| (k, if k == k0 { x0 } else { w.indent }, if k == k1 { x1 } else { w.row_width(k) })).collect()
    }

    /// Visual column of line `l` shown at column `x` of its row `k`.
    pub fn unplace(&self, l: usize, k: usize, x: usize) -> usize {
        self.of(l).map_or(x, |w| w.unplace(k, x))
    }

    /// Cuts the lines of `doc` longer than `width` columns (again only when needed).
    pub fn update(&mut self, doc: &Document, width: usize) {
        let key = (doc.version, width, doc.tab_size);
        if key == self.key {
            return;
        }
        let same_width = (self.key.1, self.key.2) == (width, doc.tab_size);
        self.key = key;
        let new = &doc.rope;
        // the lines that changed (first..=last, in the old and the new text); those before keep
        // their cuts, those after too, moved by the lines added or removed
        // one line changed, from its char `at`: how it was cut is taken up (`cut_from`)
        let mut one_line: Option<usize> = None;
        let (first, old_last, new_last, delta) = match self.rope.as_ref().filter(|_| same_width) {
            Some(old) => {
                let (p, s) = crate::document::common_ends(old, new);
                let delta = new.len_lines() as isize - old.len_lines() as isize;
                let (first, old_last, new_last) = (new.byte_to_line(p), old.byte_to_line(old.len_bytes() - s), new.byte_to_line(new.len_bytes() - s));
                if first == old_last && first == new_last {
                    one_line = Some(new.byte_to_char(p) - new.line_to_char(first));
                }
                (first, old_last, new_last, delta)
            }
            None => (0, usize::MAX, new.len_lines().saturating_sub(1), 0),
        };
        self.rope = Some(new.clone());
        let old = std::mem::take(&mut self.lines);
        let mut tail = Vec::new();
        let mut was: Option<Wrap> = None;
        for (l, w) in old {
            if l < first {
                self.lines.push((l, w));
            } else if l > old_last {
                tail.push(((l as isize + delta) as usize, w));
            } else if one_line.is_some() {
                was = Some(w);
            }
        }
        for l in first..=new_last.min(new.len_lines().saturating_sub(1)) {
            // at most tab_size columns per char: most lines are known to fit without counting
            if doc.line_len(l) * doc.tab_size.max(1) <= width && doc.line_len(l) <= width {
                continue;
            }
            let old = was.as_ref().zip(one_line);
            if let Some(w) = cut_from(doc, l, width, old) {
                self.lines.push((l, w));
            }
        }
        self.lines.extend(tail);
    }
}

/// How line `l` is cut to fit `width` columns, None when it fits. With `old` (how the line was cut
/// before a change at its char `at`), its rows before the change stay and the line is cut again
/// from just before it: a minified line of millions of chars is not cut again whole at each key.
fn cut_from(doc: &Document, l: usize, width: usize, old: Option<(&Wrap, usize)>) -> Option<Wrap> {
    let ts = doc.tab_size.max(1);
    let width = width.max(8);
    let lead = doc.vcol(l, doc.indent_len(l));
    // a deep indentation would leave no room: the continuation rows start at the left then
    let indent = if lead <= width / 2 { lead } else { 0 };
    let (mut starts, mut chars, mut start, mut room) = (Vec::new(), Vec::new(), 0usize, width);
    let mut from = 0;
    // the row of the change: the start of a row is decided by the text of the row before and the
    // first chars of its own, so the rows from two before it are cut again
    if let Some((w, at)) = old.filter(|(w, at)| w.indent == indent && *at > doc.indent_len(l)) {
        let keep = w.chars.partition_point(|&c| c <= at).saturating_sub(2);
        if keep > 0 {
            starts.extend_from_slice(&w.starts[..keep]);
            chars.extend_from_slice(&w.chars[..keep]);
            (start, from, room) = (w.starts[keep - 1], w.chars[keep - 1], width - indent);
        }
    }
    // (visual column, char) just after the last space of the row being filled
    let mut after_space = None;
    let mut v = start;
    let len = doc.line_len(l);
    for (i, ch) in doc.rope.line(l).chars_at(from).take(len.saturating_sub(from)).enumerate().map(|(i, c)| (i + from, c)) {
        let w = if ch == '\t' { ts - v % ts } else { 1 };
        while v + w - start > room && v > start {
            let (at, c) = after_space.filter(|(a, _)| *a > start && *a <= v).unwrap_or((v, i));
            starts.push(at);
            chars.push(c);
            start = at;
            room = width - indent;
            after_space = None;
        }
        v += w;
        if ch == ' ' || ch == '\t' {
            after_space = Some((v, i + 1));
        }
    }
    (!starts.is_empty()).then_some(Wrap { starts, chars, indent })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(text: &str) -> Document {
        let mut d = Document::new(1, 4, true);
        d.rope = ropey::Rope::from_str(text);
        d.version += 1;
        d
    }

    #[test]
    fn long_lines_are_cut_after_a_space() {
        let d = doc("short\n    aaaa bbbb cccc dddd\nxxxxxxxxxxxxxxxxxxxxxxxx\n");
        let mut w = Wraps::default();
        w.update(&d, 16);
        assert_eq!(w.of(0), None);
        // "    aaaa bbbb " fits in 16, then "cccc dddd" on a row indented by 4
        assert_eq!(w.of(1), Some(&Wrap { starts: vec![14], chars: vec![14], indent: 4 }));
        // no space: cut at the width, then every 16 columns
        assert_eq!(w.of(2), Some(&Wrap { starts: vec![16], chars: vec![16], indent: 0 }));
        assert_eq!(w.extra_rows(), vec![(1, 1), (2, 1)]);
        assert_eq!(w.rows(1), 2);
        let line = w.of(1).unwrap();
        assert_eq!(line.place(4), (0, 4));
        assert_eq!(line.place(14), (1, 4));
        assert_eq!(line.place(20), (1, 10));
        assert_eq!(line.unplace(1, 4), 14);
        assert_eq!(line.unplace(1, 0), 14);
        // past the end of the first row: its last column
        assert_eq!(line.unplace(0, 40), 13);
        assert_eq!(line.row_span(1), (14, usize::MAX));
        // a selection over the cut: the end of the first row, then the start of the second
        assert_eq!(w.spans(1, 10, 16), vec![(0, 10, 14), (1, 4, 6)]);
        assert_eq!(w.spans(1, 10, 14), vec![(0, 10, 14)]);
        assert_eq!(w.spans(0, 1, 3), vec![(0, 1, 3)]);
    }

    #[test]
    fn after_an_edit_only_the_lines_changed_are_cut_again() {
        let long = "    aaaa bbbb cccc dddd eeee";
        let text: String = (0..3000).map(|k| if k % 7 == 0 { format!("{long} {k}\n") } else { format!("x{k}\n") }).collect();
        let mut d = doc(&text);
        let mut w = Wraps::default();
        w.update(&d, 16);
        // lines added, removed, cut, joined; one edit at a time and several at once: the same as
        // cutting the whole text again
        let edits: &[(usize, usize, &str)] = &[(10, 10, "zz\n"), (500, 900, ""), (40, 41, &long[..20]), (0, 0, "\n\n"), (2000, 2003, "\n"), (3, 3, "€")];
        for (k, &(a, b, t)) in edits.iter().enumerate() {
            let len = d.rope.len_chars();
            let (a, b) = (a.min(len), b.min(len));
            d.rope.remove(a..b);
            d.rope.insert(a, t);
            if k % 2 == 1 {
                d.rope.insert(d.rope.len_chars() / 2, &format!("{long}\n"));
            }
            d.version += 1;
            w.update(&d, 16);
            let mut full = Wraps::default();
            full.update(&d, 16);
            assert_eq!(w.lines, full.lines, "after edit {k}");
        }
        // an undo: an older clone of the text comes back
        let before = d.rope.clone();
        d.rope.insert(100, "yy\n");
        d.version += 1;
        w.update(&d, 16);
        d.rope = before;
        d.version += 1;
        w.update(&d, 16);
        let mut full = Wraps::default();
        full.update(&d, 16);
        assert_eq!(w.lines, full.lines);
    }

    #[test]
    fn a_long_line_is_cut_again_from_the_change_only() {
        // words and tabs of every length on one line of a minified file
        let line: String = (0..4000).map(|k| match k % 13 { 0 => " ".to_string(), 5 => "\t".to_string(), _ => ((b'a' + (k % 26) as u8) as char).to_string() }).collect();
        let mut d = doc(&format!("    {line}\nend\n"));
        let mut w = Wraps::default();
        w.update(&d, 40);
        // typed at the end, in the middle, a space that moves a cut, a char removed, in the indentation
        for (at, del, text) in [(4003, 0, "zz"), (2000, 0, " "), (2001, 0, "longword"), (1500, 3, ""), (2, 0, " "), (60, 0, "\t")] {
            d.rope.remove(at..at + del);
            d.rope.insert(at, text);
            d.version += 1;
            w.update(&d, 40);
            let mut full = Wraps::default();
            full.update(&d, 40);
            assert_eq!(w.lines, full.lines, "after the edit at {at}");
        }
    }

    #[test]
    fn arrows_move_by_rows_of_the_screen() {
        let mut d = doc("    aaaa bbbb cccc dddd\nend\n");
        let mut w = Wraps::default();
        w.update(&d, 16);
        d.wraps = w;
        // on "bbbb" (column 10), down: same column of the second row ("cccc dddd" from 14, at 4)
        d.sels = vec![crate::document::Sel::cursor(10)];
        d.move_sels(crate::document::Motion::Down, false);
        assert_eq!(d.sels[0].head, 20);
        d.move_sels(crate::document::Motion::Down, false);
        assert_eq!(d.line_col(d.sels[0].head), (1, 3));
        d.move_sels(crate::document::Motion::Up, false);
        d.move_sels(crate::document::Motion::Up, false);
        assert_eq!(d.sels[0].head, 10);
    }

    /// With tabs the visual columns and the chars of a row start differ: both are kept.
    #[test]
    fn rows_know_their_first_char() {
        let d = doc("\taaaa bbbb\tcccc dddd eeee\n");
        let mut w = Wraps::default();
        w.update(&d, 16);
        let line = w.of(0).unwrap();
        for k in 1..=line.starts.len() {
            let (c, v) = line.row_start(k);
            assert_eq!(d.vcol(0, c), v, "row {k}: {line:?}");
        }
    }

    #[test]
    fn deep_indentation_restarts_at_the_left() {
        let d = doc(&format!("{}{}\n", " ".repeat(12), "word ".repeat(6)));
        let mut w = Wraps::default();
        w.update(&d, 20);
        let line = w.of(0).unwrap();
        assert_eq!(line.indent, 0);
        assert!(line.starts.windows(2).all(|p| p[1] - p[0] <= 20), "{:?}", line.starts);
    }
}
