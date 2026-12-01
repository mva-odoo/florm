//! Find / replace in the current file.

use super::*;

/// Beyond this size, the find bar searches in the background while the text changes.
const FIND_IN_BACKGROUND: usize = 512 * 1024;

/// `matches` found in `old` moved to `new` (chars): those in the part changed are dropped.
fn move_matches(matches: &mut Vec<(usize, usize)>, old: &ropey::Rope, new: &ropey::Rope) {
    let (p, s) = document::common_ends(old, new);
    let (p, end) = (old.byte_to_char(p), old.byte_to_char(old.len_bytes() - s));
    let delta = new.len_chars() as isize - old.len_chars() as isize;
    matches.retain(|&(a, b)| b <= p || a >= end);
    for m in matches.iter_mut().filter(|m| m.0 >= end) {
        *m = ((m.0 as isize + delta) as usize, (m.1 as isize + delta) as usize);
    }
}

impl App {
    /// The matches of the find bar, complete (Enter, select all, replace).
    pub(super) fn update_find(&mut self) {
        self.update_find_with(false);
    }

    /// At each frame: in a large file, searched in the background while it changes.
    pub(super) fn update_find_live(&mut self) {
        self.update_find_with(true);
    }

    /// An answer of the background search: kept if nothing changed since it was asked.
    pub(super) fn find_matches_ready(&mut self, ticket: u64, matches: Vec<(usize, usize)>) {
        if ticket != self.find.ticket {
            return;
        }
        let Some(doc) = self.docs.get(self.active) else { return };
        let scope = self.find.key.as_ref().and_then(|k| k.6);
        self.find.matches = matches;
        if let Some((s, e)) = scope {
            self.find.matches.retain(|&(a, b)| a >= s && b <= e);
        }
        self.find.last_text = Some(doc.rope.clone());
        self.find.searched = true;
    }

    fn update_find_with(&mut self, live: bool) {
        let smart = self.settings.smartcase_search;
        if !self.find.open {
            if self.find.in_sel {
                self.find.in_sel = false;
                self.docs.iter_mut().for_each(|d| d.find_scope = None);
            }
            return;
        }
        let Some(doc) = self.docs.get(self.active) else { return };
        let f = &self.find;
        let scope = if f.in_sel { doc.find_scope } else { None };
        let key = (doc.uid, doc.version, f.query.clone(), f.case, f.regex, f.whole, scope);
        // complete for this text (not waiting for the background)
        if self.find.key.as_ref() == Some(&key) && (live || self.find.searched) {
            return;
        }
        let old_key = self.find.key.replace(key);
        self.find.ticket += 1;
        self.find.searched = false;
        let f = &mut self.find;
        if f.query.is_empty() {
            f.matches.clear();
            f.error = None;
            return;
        }
        let case = crate::search::smart_case(&f.query, f.case, smart);
        let re_key = (f.query.clone(), case, f.regex, f.whole);
        let re = match &f.re {
            Some((k, re)) if *k == re_key => re.clone(),
            _ => match document::build_regex(&f.query, case, f.regex, f.whole) {
                Ok(re) => {
                    f.re = Some((re_key, re.clone()));
                    re
                }
                Err(e) => {
                    f.matches.clear();
                    f.error = Some(e);
                    return;
                }
            },
        };
        f.error = None;
        let filter = move |m: &mut Vec<(usize, usize)>| {
            if let Some((s, e)) = scope {
                m.retain(|&(a, b)| a >= s && b <= e);
            }
        };
        if live && doc.rope.len_bytes() > FIND_IN_BACKGROUND {
            // meanwhile, the matches outside the part changed are moved (another file: none)
            match f.last_text.take().filter(|_| old_key.as_ref().is_some_and(|k| k.0 == doc.uid)) {
                Some(old) => move_matches(&mut f.matches, &old, &doc.rope),
                None => f.matches.clear(),
            }
            f.last_text = Some(doc.rope.clone());
            let (rope, ticket) = (doc.rope.clone(), f.ticket);
            self.jobs.spawn(move || JobResult::FindMatches { ticket, matches: document::find_in(&rope, &re) });
            return;
        }
        let mut m = document::find_in(&doc.rope, &re);
        filter(&mut m);
        f.matches = m;
        f.last_text = Some(doc.rope.clone());
        f.searched = true;
    }

    pub(super) fn find_step(&mut self, forward: bool, from_start: bool) {
        self.find.open = true;
        self.update_find();
        let m = &self.find.matches;
        if m.is_empty() {
            return;
        }
        let Some(doc) = self.docs.get_mut(self.active) else { return };
        let p = doc.primary_sel();
        let idx = if from_start {
            m.iter().position(|&(a, _)| a >= p.start()).unwrap_or(0)
        } else if forward {
            m.iter().position(|&(a, _)| a >= p.end() && (a, a) != (p.start(), p.end())).unwrap_or(0)
        } else {
            m.iter().rposition(|&(a, _)| a < p.start()).unwrap_or(m.len() - 1)
        };
        let (a, b) = m[idx];
        doc.sels = vec![Sel::range(a, b)];
        doc.primary = 0;
        doc.scroll_to_cursor = true;
        doc.center_cursor = true;
    }

    pub(super) fn find_select_all(&mut self, ctx: &egui::Context) {
        self.update_find();
        if self.find.matches.is_empty() {
            return;
        }
        if let Some(doc) = self.docs.get_mut(self.active) {
            doc.sels = self.find.matches.iter().map(|&(a, b)| Sel::range(a, b)).collect();
            doc.primary = 0;
            doc.normalize();
            doc.scroll_to_cursor = true;
        }
        self.find.open = false;
        self.focus_editor(ctx);
    }

    pub(super) fn replace_one(&mut self) {
        self.update_find();
        let smart = self.settings.smartcase_search;
        let f = &self.find;
        let Ok(re) = document::build_regex(&f.query, crate::search::smart_case(&f.query, f.case, smart), f.regex, f.whole) else { return };
        let Some(doc) = self.docs.get_mut(self.active) else { return };
        if doc.read_only {
            return;
        }
        let p = doc.primary_sel();
        if f.matches.iter().any(|&(a, b)| a == p.start() && b == p.end()) {
            let edits = document::replacements(&doc.rope, &re, &f.replacement, f.regex, f.preserve, Some((p.start(), p.end())));
            if let Some((a, b, new)) = edits.into_iter().next() {
                let delta = new.chars().count() as isize - (b - a) as isize;
                doc.replace_range(a, b, &new);
                if let Some((s, e)) = doc.find_scope.as_mut() {
                    *e = (*e as isize + delta).max(*s as isize) as usize;
                }
                let end = doc.primary_sel().end();
                doc.sels = vec![Sel::cursor(end)];
                doc.primary = 0;
            }
        }
        self.find_step(true, true);
    }

    pub(super) fn replace_all(&mut self) {
        let smart = self.settings.smartcase_search;
        let f = &self.find;
        let Ok(re) = document::build_regex(&f.query, crate::search::smart_case(&f.query, f.case, smart), f.regex, f.whole) else { return };
        let Some(doc) = self.docs.get_mut(self.active) else { return };
        if doc.read_only || f.query.is_empty() {
            return;
        }
        let scope = if f.in_sel { doc.find_scope } else { None };
        let edits = document::replacements(&doc.rope, &re, &f.replacement, f.regex, f.preserve, scope);
        let n = edits.len();
        if n == 0 {
            return;
        }
        let delta: isize = edits.iter().map(|(a, b, t)| t.chars().count() as isize - (b - a) as isize).sum();
        doc.replace_keep(EditKind::Other, edits);
        if let Some((s, e)) = doc.find_scope.as_mut() {
            *e = (*e as isize + delta).max(*s as isize) as usize;
        }
        let where_ = if scope.is_some() { t!(" dans la sélection", " in the selection") } else { "" };
        self.set_status(tf!("{n} remplacement(s){where_}", "{n} replacement(s){where_}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_outside_the_part_changed_are_moved() {
        let old = ropey::Rope::from_str("foo bar foo bar foo");
        let mut new = old.clone();
        new.insert(9, "xx");
        // "foo" at 0, 8 (cut by the edit: "fxxoo") and 16
        let mut m = vec![(0, 3), (8, 11), (16, 19)];
        move_matches(&mut m, &old, &new);
        assert_eq!(m, vec![(0, 3), (18, 21)]);
        assert_eq!(new.slice(18..21).to_string(), "foo");
    }
}
