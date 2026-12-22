//! Pull requests of GitHub (through `gh`): list, description and conversation, commits, diff,
//! comments on lines (read, answered, resolved, written from the diff) with their suggestions
//! applied in the files, and shown in the editor; checks, reviews, merge, reviewers (read only),
//! files viewed.

use crate::menu::{MenuExt, RightMenu};
use super::*;
use crate::github::{self, Part};
use history::{DiffAct, DiffClick};
use super::pr_claude::{to_claude_bar, to_claude_tick};

/// `gh pr list --state` values and their labels (French, English).
pub(super) const STATES: [(&str, &str, &str); 4] = [("open", "Ouvertes", "Open"), ("merged", "Fusionnées", "Merged"), ("closed", "Fermées", "Closed"), ("all", "Toutes", "All")];

/// Key of the kept remarks of the AI review, published together.
const DRAFT_AI: &str = "ai";

/// `gh pr merge` methods and their labels.
const MERGE_METHODS: [(&str, &str, &str); 3] = [("merge", "Commit de fusion", "Merge commit"), ("squash", "Squash", "Squash"), ("rebase", "Rebase", "Rebase")];

#[derive(Default, Clone, Copy, PartialEq)]
pub(super) enum PrSection {
    #[default]
    Conversation,
    Commits,
    Files,
}

/// A diff shown in the view, with its folded files and where to scroll.
#[derive(Default)]
struct PrDiff {
    diff: Option<HistoryDiff>,
    loading: bool,
    collapsed: HashSet<usize>,
    jump: Option<history::FileJump>,
}

impl PrDiff {
    fn set(&mut self, text: String) {
        let text = if text.trim().is_empty() { t!("(aucune différence)", "(no difference)").to_string() } else { text };
        let lines = history::parse_diff(&text);
        let files = history::diff_files(&lines);
        self.loading = false;
        self.diff = Some(HistoryDiff { hash: String::new(), path: None, text, lines, files });
    }
}

#[derive(Default)]
pub(super) struct PrUi {
    /// Repository of the list: the current one at first, another one chosen in the list.
    pub(super) repo: Option<PathBuf>,
    /// Branch checked out in `repo` (from the git status of all the repositories).
    pub(super) branch: Option<String>,
    /// For (branch, commit of the pull request): its commit is in that branch (asked to git).
    /// The same name is not enough: `master` here and the `master` of a fork are not the same.
    pub(super) head_ok: Option<((String, String), Option<bool>)>,
    list: Option<Result<Vec<github::PrSummary>, String>>,
    loading: bool,
    state: usize,
    /// Index in `github::WHO`: all, mine, to review…
    who: usize,
    filter: String,
    selected: Option<u64>,
    pub(super) detail: Option<Result<github::PrDetail, String>>,
    detail_loading: bool,
    section: PrSection,
    show_resolved: bool,
    /// The whole pull request ("Fichiers").
    files: PrDiff,
    /// The commit chosen in "Commits" and its own changes.
    commit: Option<String>,
    commit_diff: PrDiff,
    /// The conversations on lines ticked to be handled by Claude (their id).
    pub(super) to_claude: HashSet<String>,
    /// Comments whose suggestion was applied.
    applied: HashSet<String>,
    /// Lines added (or removed) by the suggestions applied, per file: (last line replaced, delta),
    /// to find the lines of the next ones.
    shifts: HashMap<String, Vec<(usize, isize)>>,
    /// Comments on lines shown in the editor (when the branch of the pull request is checked out):
    /// file → (line, text).
    pub(super) notes: HashMap<PathBuf, Vec<(usize, String)>>,
    busy: bool,
    /// AI review of the selected pull request: remarks proposed, published only when asked.
    pub(super) ai: ai_review::AiReview,
    /// The pull request just created from here: GitHub takes a few seconds to know it.
    created: Option<u64>,
    /// Index in `MERGE_METHODS`, and the branch deleted once merged.
    merge_method: usize,
    delete_branch: bool,
    /// All the checks shown (else only those that fail).
    all_checks: bool,
}

impl PrUi {
    /// A list (`gh pr list --json`) and its first pull request, for the pictures of `snapshot`.
    #[cfg(test)]
    pub(super) fn fake(&mut self, json: &str) {
        let list: Vec<github::PrSummary> = serde_json::from_str(json).unwrap();
        let p = list[0].clone();
        self.selected = Some(p.number);
        let commit = |oid: &str, title: &str| github::Commit { oid: oid.into(), message_headline: title.into(), message_body: String::new(), authors: Vec::new(), committed_date: "2026-12-20T11:00:00Z".into() };
        let check = |name: &str, state| github::Check { name: name.into(), workflow: "ci".into(), state, url: "https://example.com".into(), description: String::new() };
        self.detail = Some(Ok(github::PrDetail {
            commits: vec![commit("299aa47c", "[IMP] op,st: add domains in settings"), commit("ba347c01", "review comment")],
            checks: vec![check("internal", github::CheckState::Fail), check("style", github::CheckState::Pass)],
            review_decision: "REVIEW_REQUIRED".into(),
            number: p.number, title: p.title, author: p.author.login, state: p.state, head: p.head_ref_name, base: p.base_ref_name,
            body: "Le texte **de la demande**, sur une ligne ou deux.".into(), created_at: p.updated_at, ..Default::default()
        }));
        (self.list, self.loading, self.detail_loading) = (Some(Ok(list)), false, false);
    }

    /// The state and the resolved conversations of the settings: at the start, and when they change.
    pub(super) fn apply_settings(&mut self, state: &str, who: &str, show_resolved: bool) {
        self.state = STATES.iter().position(|(k, _, _)| *k == state).unwrap_or(0);
        self.who = github::WHO_KEYS.iter().position(|k| *k == who).unwrap_or(1);
        self.show_resolved = show_resolved;
    }
}

/// What the pull request view asked for during the frame.
pub(super) enum PrAct {
    Reload,
    /// `gh auth login` typed in a terminal.
    Login,
    Repo(PathBuf),
    Select(u64),
    Checkout(u64),
    Web(u64),
    Commit(String),
    /// The commit shown in the Git view (fetched first when it is not in the repository).
    CommitInGit(String),
    Open(String, usize),
    Apply { id: String, path: String, start: usize, end: usize, text: String },
    /// Ask Claude for a review of the pull request.
    AiReview,
    /// Publish the kept remarks of the AI review.
    AiPublish,
    Ai(ai_review::NoteAct),
    /// `gh` commands on the pull request, then read again; `draft`: the draft they send.
    Gh { label: String, cmds: Vec<Vec<String>>, draft: Option<String> },
    /// Same, asked first: it cannot be undone.
    Ask { title: String, msg: String, yes: String, label: String, cmds: Vec<Vec<String>> },
    Viewed(String, bool),
    /// The log of a GitHub Actions job (name of the check, job).
    Log(String, u64),
    /// The same log given to Claude, to find why the check fails and fix it.
    FixLog(String, u64),
    /// Something copied, said in the status bar.
    Copied(String),
    /// The conversations ticked sent to Claude, to handle them in the code.
    ToClaude,
    /// 🗺 The pull request explained idea by idea.
    Explain,
    /// 🗺 A conversation (its id) explained.
    ExplainThread(String),
    /// A reply sent in a conversation on lines (its id, the text).
    Reply(String, String),
    /// A conversation on lines marked as resolved (true) or reopened.
    Resolve(String, bool),
}

/// Where the text being written is kept (a reply, a review) until GitHub took it: an error keeps it.
fn draft_id(key: &str) -> egui::Id {
    egui::Id::unique("pr_draft").with(key)
}

/// 🗺 under a conversation: Claude explains it step by step.
fn explain_button(ui: &mut egui::Ui) -> bool {
    ui.small_button(t!("🗺 Expliquer ce commentaire", "🗺 Explain this comment"))
        .on_hover_text(t!("Claude reformule ce que le relecteur demande, dit s'il a raison et pourquoi, et ce que ça changerait, dans l'onglet Claude", "Claude rephrases what the reviewer asks, says whether they are right and why, and what it would change, in the Claude tab"))
        .clicked()
}

impl App {
    /// The "Pull requests" tab, loaded for the selected repository.
    pub(super) fn open_pulls(&mut self) {
        self.open_view_tab(document::View::PullRequests, "Pull requests".into());
        self.pulls_load();
    }

    /// The pull requests read, wherever the view is shown.
    pub(super) fn pulls_load(&mut self) {
        // the one chosen in the view stays; else the current repository, else the first one of the
        // folder, those on GitHub first (a folder of projects may begin with a GitLab one)
        let current = self.repo.clone().into_iter().chain(self.repos.iter().cloned());
        let repo = self.pr.repo.clone().filter(|r| self.repos.contains(r)).or_else(|| current.clone().find(|r| github::on_github(r))).or_else(|| current.clone().next());
        if self.pr.list.is_none() || self.pr.repo != repo {
            self.load_prs(repo);
        }
    }

    /// The list read again with the settings just changed (only if it was read before).
    pub(super) fn reload_prs(&mut self) {
        if self.pr.list.is_some() {
            if let Some(repo) = self.pr.repo.clone() {
                self.load_prs(Some(repo));
            }
        }
    }

    fn load_prs(&mut self, repo: Option<PathBuf>) {
        let Some(repo) = repo else {
            self.pr.list = Some(Err(t!("Aucun dépôt git dans ce dossier.", "No git repository in this folder.").into()));
            return;
        };
        if self.pr.repo.as_ref() != Some(&repo) {
            self.pr.selected = None;
            self.pr.detail = None;
            self.pr.files = PrDiff::default();
            self.pr.list = None;
            self.pr.notes.clear();
            self.pr.branch = None;
            self.pr.ai = Default::default();
            // its branch comes with the status of the repositories
            self.git_refresh();
        }
        self.pr.repo = Some(repo.clone());
        self.pr.loading = true;
        let (state, who) = (STATES[self.pr.state].0, github::WHO[self.pr.who].0);
        self.jobs.spawn(move || JobResult::PrList(repo.clone(), github::list(&repo, state, who)));
    }

    pub(super) fn load_pr(&mut self, n: u64) {
        let Some(repo) = self.pr.repo.clone() else { return };
        if self.pr.selected != Some(n) {
            self.pr.files = PrDiff::default();
            self.pr.commit = None;
            self.pr.commit_diff = PrDiff::default();
            self.pr.applied.clear();
            self.pr.shifts.clear();
            self.pr.ai = Default::default();
        }
        self.pr.selected = Some(n);
        self.pr.detail_loading = true;
        let soon = self.pr.created == Some(n);
        self.jobs.spawn(move || JobResult::PrDetail(repo.clone(), n, if soon { github::detail_soon(&repo, n) } else { github::detail(&repo, n) }));
    }

    /// The pull request just created, shown in the tab; the list is read again once GitHub
    /// knows it (until then it is not in it).
    pub(super) fn show_created_pr(&mut self, repo: PathBuf, n: u64) {
        self.pr.created = Some(n);
        let same = self.pr.repo.as_ref() == Some(&repo) && self.pr.list.is_some();
        self.open_pr(repo.clone(), n);
        if same {
            self.load_prs(Some(repo));
        }
    }

    pub(super) fn pr_log_loaded(&mut self, name: String, r: Result<String, String>) {
        match r {
            Ok(text) => self.new_scratch(tf!("Log : {name}", "Log: {name}"), text, "Plain Text", true),
            Err(e) => {
                self.log(e.clone());
                self.set_error(tf!("Log de {name} : échec — {}", "Log of {name}: failed — {}", e.lines().next().unwrap_or("")));
            }
        }
    }

    /// The log of a failing check given to Claude (in the conversation shown if nothing was said
    /// in it yet in this folder, else in a new one).
    pub(super) fn pr_log_to_claude(&mut self, repo: PathBuf, what: String, r: Result<String, String>) {
        let mut f = what.split('\u{1f}');
        let (name, n, head) = (f.next().unwrap_or(""), f.next().unwrap_or(""), f.next().unwrap_or(""));
        let log = match r {
            Ok(l) => l,
            Err(e) => {
                self.set_error(tf!("Log de {name} : échec — {}", "Log of {name}: failed — {}", e.lines().next().unwrap_or("")));
                return;
            }
        };
        let lines: Vec<&str> = log.lines().collect();
        let tail = lines[lines.len().saturating_sub(200)..].join("\n");
        let text = tf!(
            "Le check CI « {name} » de la pull request #{n} (branche {head}) échoue. Voici la fin de son log :\n\n```\n{tail}\n```\n\nTrouve la cause et corrige-la.",
            "The CI check “{name}” of pull request #{n} (branch {head}) fails. Here is the end of its log:\n\n```\n{tail}\n```\n\nFind the cause and fix it."
        );
        if !(self.claude.is_empty() && self.claude.dir.as_deref() == Some(repo.as_path())) {
            self.claude_new_in(repo);
        }
        self.open_claude();
        if self.claude_send_text(text) {
            self.set_status(tf!("Log de {name} envoyé à Claude", "Log of {name} sent to Claude"));
        }
    }

    pub(super) fn pr_list_loaded(&mut self, repo: PathBuf, r: Result<Vec<github::PrSummary>, String>) {
        if self.pr.repo.as_ref() == Some(&repo) {
            self.pr.loading = false;
            self.pr.list = Some(r);
        }
    }

    pub(super) fn pr_detail_loaded(&mut self, repo: PathBuf, n: u64, r: Result<github::PrDetail, String>) {
        if self.pr.repo.as_ref() != Some(&repo) || self.pr.selected != Some(n) {
            return;
        }
        self.pr.detail_loading = false;
        if let Ok(d) = &r {
            let fresh = self.pr.files.diff.is_none();
            self.pr.files.set(d.diff.clone());
            // the files viewed folded, like on GitHub
            if let (true, Some(diff)) = (fresh, &self.pr.files.diff) {
                self.pr.files.collapsed.extend(diff.files.iter().filter(|f| d.viewed.contains(&f.path)).map(|f| f.start));
            }
            // the list follows what changed (merged, closed, ready, approved…)
            if let Some(Ok(list)) = &mut self.pr.list {
                if let Some(s) = list.iter_mut().find(|s| s.number == d.number) {
                    (s.state, s.is_draft, s.title) = (d.state.clone(), d.is_draft, d.title.clone());
                    s.review_decision = Some(d.review_decision.clone()).filter(|x| !x.is_empty());
                }
            }
        }
        // the one just created: once GitHub knows it, the list read before may lack it
        if self.pr.created == Some(n) && r.is_ok() {
            self.pr.created = None;
            let listed = matches!(&self.pr.list, Some(Ok(list)) if list.iter().any(|s| s.number == n));
            if !listed && !self.pr.loading {
                self.load_prs(Some(repo));
            }
        }
        self.pr.detail = Some(r);
        self.pr_update_notes();
    }

    pub(super) fn pr_commit_diff_loaded(&mut self, sha: String, r: Result<String, String>) {
        if self.pr.commit.as_deref() == Some(sha.as_str()) {
            self.pr.commit_diff.set(r.unwrap_or_else(|e| e));
        }
    }

    /// End of a `gh` command; `reload`: the pull request to read again (a comment was sent),
    /// `draft`: the comment sent, cleared when it worked.
    pub(super) fn pr_op_done(&mut self, label: String, r: Result<String, String>, reload: Option<u64>, draft: Option<String>) {
        self.pr.busy = false;
        match r {
            Ok(out) => {
                if !out.is_empty() && reload.is_none() {
                    self.log(out);
                }
                self.set_status(tf!("{label} : OK", "{label}: OK"));
                // the kept remarks of the AI review, published: they go
                if draft.as_deref() == Some(DRAFT_AI) {
                    self.pr.ai.notes.retain(|n| !n.keep);
                }
                // a reply or a review sent: its field closes
                if let Some(key) = draft.as_deref().filter(|k| *k != DRAFT_AI) {
                    self.egui_ctx.data_mut(|d| {
                        d.remove_temp::<String>(draft_id(key));
                        d.remove_temp::<(String, String)>(draft_id(key));
                    });
                }
                if let Some(n) = reload.filter(|n| self.pr.selected == Some(*n)) {
                    self.load_pr(n);
                }
            }
            Err(e) => {
                self.log(e.clone());
                self.set_error(tf!("{label} : échec — {}", "{label}: failed — {}", e.lines().next().unwrap_or("")));
            }
        }
        self.git_refresh();
    }

    /// The branch of the pull request is the one checked out in its repository: same name, and
    /// its last commit in it (commits made here since are fine).
    fn pr_checked_out(&self) -> bool {
        let Some(Ok(d)) = &self.pr.detail else { return false };
        self.pr.branch.as_deref() == Some(d.head.as_str())
            && self.pr.head_ok.as_ref().is_some_and(|((b, oid), ok)| *b == d.head && *oid == d.head_oid && *ok == Some(true))
    }

    /// Asks git whether the commit of the pull request is in the branch of the same name.
    fn pr_check_head(&mut self) {
        let (Some(Ok(d)), Some(repo)) = (&self.pr.detail, &self.pr.repo) else { return };
        if self.pr.branch.as_deref() != Some(d.head.as_str()) || d.head_oid.is_empty() {
            return;
        }
        let key = (d.head.clone(), d.head_oid.clone());
        if self.pr.head_ok.as_ref().is_some_and(|(k, _)| *k == key) {
            return;
        }
        self.pr.head_ok = Some((key.clone(), None));
        let repo = repo.clone();
        self.jobs.spawn(move || {
            let ok = git::run(&repo, &["merge-base", "--is-ancestor", &key.1, "HEAD"]).is_ok();
            JobResult::PrHeadOk(key, ok)
        });
    }

    pub(super) fn pr_head_checked(&mut self, key: (String, String), ok: bool) {
        if self.pr.head_ok.as_ref().is_some_and(|(k, _)| *k == key) {
            self.pr.head_ok = Some((key, Some(ok)));
            self.pr_update_notes();
        }
    }

    /// Comments on lines shown in the editor, when the branch of the pull request is checked out.
    pub(super) fn pr_update_notes(&mut self) {
        self.pr_check_head();
        let mut notes: HashMap<PathBuf, Vec<(usize, String)>> = HashMap::new();
        if let (true, Some(Ok(d)), Some(repo)) = (self.pr_checked_out(), &self.pr.detail, &self.pr.repo) {
            for t in d.threads.iter().filter(|t| !t.resolved) {
                let (Some(line), Some(first)) = (t.line, t.comments.first()) else { continue };
                let body: String = first.body.lines().take(6).collect::<Vec<_>>().join("\n");
                let more = match t.comments.len() {
                    1 => String::new(),
                    n => tf!("\n(+{} réponse(s))", "\n(+{} reply(ies))", n - 1),
                };
                notes.entry(repo.join(&t.path)).or_default().push((line - 1, tf!("💬 PR #{} · {} :\n{body}{more}", "💬 PR #{} · {}:\n{body}{more}", d.number, first.author)));
            }
        }
        self.ai_editor_notes(&mut notes);
        self.pr.notes = notes;
    }

    /// The repository and the filters of the list, in the title bar.
    pub(super) fn pulls_bar(&mut self, ui: &mut egui::Ui) {
        let mut act: Option<PrAct> = None;
        let repo_name = self.pr.repo.as_deref().map(|r| self.repo_label(r)).unwrap_or_default();
        let repo_choices: Vec<(PathBuf, String)> = self.repos.iter().map(|r| (r.clone(), self.repo_label(r))).collect();
        let p = &mut self.pr;
        if repo_choices.len() > 1 {
            let labels: Vec<String> = repo_choices.iter().map(|(_, l)| l.clone()).collect();
            let current = repo_choices.iter().position(|(r, _)| p.repo.as_ref() == Some(r));
            if let Some(k) = crate::view_bar::repo_chip(ui, "pr_repo", &repo_name, &labels, current).filter(|k| Some(*k) != current) {
                act = Some(PrAct::Repo(repo_choices[k].0.clone()));
            }
            crate::view_bar::sep(ui);
        }
        let before = (p.state, p.who);
        // greyed while there is no list to filter
        let usable = matches!(p.list, Some(Ok(_)) | None);
        ui.add_enabled_ui(usable, |ui| {
            ui.menu(format!("{} ▾", t!(github::WHO[p.who].1, github::WHO[p.who].2)), |ui| {
                for (k, (_, fr, en)) in github::WHO.iter().enumerate() {
                    if ui.selectable_value(&mut p.who, k, t!(*fr, *en)).clicked() {
                        ui.close();
                    }
                }
            });
            ui.menu(format!("{} ▾", t!(STATES[p.state].1, STATES[p.state].2)), |ui| {
                for (k, (_, fr, en)) in STATES.iter().enumerate() {
                    if ui.selectable_value(&mut p.state, k, t!(*fr, *en)).clicked() {
                        ui.close();
                    }
                }
            });
        });
        if before != (p.state, p.who) {
            act = Some(PrAct::Reload);
        }
        // at the right, as in Git
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if crate::view_bar::controls(ui, None, Some(t!("Recharger la liste", "Reload the list")), None) == Some(crate::view_bar::BarAct::Refresh) {
                act = Some(PrAct::Reload);
            }
            if p.loading || p.busy {
                spinner(ui);
            }
            ui.add_enabled_ui(usable, |ui| crate::input::add_in_bar(ui, egui::TextEdit::singleline(&mut p.filter).hint_text(t!("Filtrer les pull requests", "Filter the pull requests")).desired_width(220.0)))
                .response
                .on_hover_text(t!("Titre, auteur, branche ou numéro", "Title, author, branch or number"));
        });
        self.pulls_act(act);
    }

    pub(super) fn pulls_ui(&mut self, ui: &mut egui::Ui) {
        let in_tab = self.docs.iter().any(|d| d.view == document::View::PullRequests);
        if self.install_guide(ui, crate::tools::Tool::Gh, in_tab) {
            return;
        }
        // gh just installed: the list again
        if matches!(&self.pr.list, Some(Err(e)) if *e == github::not_installed()) {
            self.pr.list = None;
            self.pulls_load();
        }
        let mut act: Option<PrAct> = None;
        let accent = self.hl.colors.accent;
        self.pr_check_head();
        let checked_out = self.pr_checked_out();
        let side = self.show_sidebar;
        let (fill, edge) = (self.hl.surfaces().surface, self.hl.edge());
        let p = &mut self.pr;
        let cache = &mut self.md_cache;

        // one of the two can take all the room (the pull request only when one is shown)
        let view = egui::Id::unique("pr_view");
        let mut maxed = maximize::maxed(ui.ctx(), view);
        let shown = matches!(p.detail, Some(Ok(_)));
        if maxed == Some("detail") && !shown && !p.detail_loading {
            maximize::restore(ui.ctx(), view);
            maxed = None;
        }

        // ------------------------------------------------ list
        let list_ui = |ui: &mut egui::Ui, p: &mut PrUi, act: &mut Option<PrAct>| {
            let list = match &p.list {
                None => {
                    egui::Frame::NONE.inner_margin(16.0).show(ui, |ui| spinner(ui));
                    return;
                }
                Some(Err(e)) => {
                    // not logged in: a short line here, what to do in the middle of the view
                    egui::Frame::NONE.inner_margin(16.0).show(ui, |ui| {
                        if e == github::not_logged() {
                            ui.label(RichText::new(t!("Pas connecté à GitHub", "Not logged in to GitHub")).size(13.0).weak());
                        } else {
                            ui.label(RichText::new(e).size(13.0).color(err()));
                        }
                    });
                    return;
                }
                Some(Ok(l)) => l,
            };
            let f = p.filter.to_lowercase();
            let shown: Vec<&github::PrSummary> = list
                .iter()
                .filter(|pr| {
                    f.is_empty()
                        || pr.title.to_lowercase().contains(&f)
                        || pr.author.login.to_lowercase().contains(&f)
                        || pr.head_ref_name.to_lowercase().contains(&f)
                        || pr.number.to_string() == f.trim_start_matches('#')
                })
                .collect();
            if shown.is_empty() {
                egui::Frame::NONE.inner_margin(16.0).show(ui, |ui| ui.label(RichText::new(t!("Aucune pull request", "No pull request")).size(13.0).weak()));
                return;
            }
            // the open ones sorted by what they wait for, a section each
            let sections: Vec<(&str, Vec<&github::PrSummary>)> = if STATES[p.state].0 == "open" {
                let mut s: Vec<(&str, Vec<&github::PrSummary>)> = [
                    t!("Changements demandés", "Changes requested"),
                    t!("Approuvées", "Approved"),
                    t!("En attente de relecture", "Waiting for review"),
                    t!("Brouillons", "Drafts"),
                ].into_iter().map(|t| (t, Vec::new())).collect();
                for pr in shown {
                    let k = match (pr.is_draft, pr.review_decision.as_deref()) {
                        (true, _) => 3,
                        (_, Some("CHANGES_REQUESTED")) => 0,
                        (_, Some("APPROVED")) => 1,
                        _ => 2,
                    };
                    s[k].1.push(pr);
                }
                s.retain(|(_, l)| !l.is_empty());
                s
            } else {
                vec![("", shown)]
            };
            egui::ScrollArea::vertical().id_salt("pr_list_scroll").auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for (title, prs) in sections {
                    if !title.is_empty() {
                        history::day_ui(ui, &format!("{title} · {}", prs.len()), 0.0, &[]);
                    }
                    for pr in prs {
                        let r = pr_row(ui, pr, p.selected == Some(pr.number));
                        if r.clicked() {
                            *act = Some(PrAct::Select(pr.number));
                        }
                        r.right_menu(|ui| quick_menu(ui, pr.number, &pr.url, true, act));
                    }
                }
            });
        };
        // the list at the left of the window, as the tree of the files (Ctrl+B hides it)
        if side && maxed.is_none() {
            side_column(ui, 180.0..=700.0, fill, edge, |ui| {
                list_ui(ui, p, &mut act);
                if shown {
                    maximize::corner(ui, view, "list");
                }
            });
        }

        if maxed == Some("list") {
            crate::app::work_panel(ui).show(ui, |ui| {
                list_ui(ui, p, &mut act);
                maximize::corner(ui, view, "list");
            });
        }

        // ------------------------------------------------ the selected pull request
        if maxed != Some("list") {
            egui::CentralPanel::default().frame(egui::Frame::NONE.fill(ui.visuals().extreme_bg_color).inner_margin(egui::Margin { left: 24, right: 24, top: 20, bottom: 0 })).show(ui, |ui| {
                for t in [egui::TextStyle::Body, egui::TextStyle::Button] {
                    ui.style_mut().text_styles.insert(t, egui::FontId::proportional(crate::view_bar::UI_TEXT));
                }
                let d = match &p.detail {
                    None if p.detail_loading => {
                        spinner(ui);
                        return;
                    }
                    None if matches!(&p.list, Some(Err(e)) if *e == github::not_logged()) => {
                        // nothing to choose yet: say why, and the one thing to do
                        ui.add_space((ui.available_height() * 0.3).max(20.0));
                        ui.vertical_centered(|ui| {
                            ui.label(RichText::new(t!("Pas connecté à GitHub", "Not logged in to GitHub")).size(15.0).strong());
                            ui.add_space(6.0);
                            ui.label(RichText::new(t!("Florm lit les pull requests avec la commande gh. Connecte-la une fois, par le navigateur : aucun token à créer.", "Florm reads the pull requests with the gh command. Log it in once, through the browser: no token to create.")).weak());
                            ui.add_space(12.0);
                            if ui.add(filled_button(t!("Se connecter (gh auth login)", "Log in (gh auth login)").to_string(), ui.visuals().hyperlink_color)).clicked() {
                                act = Some(PrAct::Login);
                            }
                        });
                        return;
                    }
                    None => {
                        ui.add_space(20.0);
                        ui.vertical_centered(|ui| ui.label(RichText::new(t!("Choisis une pull request à gauche", "Choose a pull request on the left")).weak()));
                        return;
                    }
                    Some(Err(e)) => {
                        ui.label(RichText::new(e).color(err()));
                        return;
                    }
                    Some(Ok(d)) => d,
                };
                // header: the actions first, at the right, the title takes the rest (under them when narrow)
                let narrow = ui.available_width() < 700.0;
                let title = |ui: &mut egui::Ui| {
                    let (_, zone, text) = history::subject_parts(&d.title);
                    ui.add(egui::Label::new(RichText::new(history::capital(text)).font(icons::semibold(19.0))).wrap()).on_hover_text(&d.title);
                    ui.horizontal(|ui| {
                        let zone = zone.map(|z| format!("{z} · ")).unwrap_or_default();
                        ui.label(RichText::new(format!("{zone}#{}", d.number)).size(13.0).weak());
                        if p.detail_loading {
                            spinner(ui);
                        }
                    });
                };
                let mut actions = |ui: &mut egui::Ui| {
                    crate::view_bar::actions(ui);
                    maximize::button(ui, view, "detail");
                    let more = crate::view_bar::icon_action(ui, "more", 28.0, t!("Autres actions", "Other actions"));
                    crate::menu::popup(egui::Popup::menu(&more)).show(|ui| quick_menu(ui, d.number, &d.url, false, &mut act));
                    if crate::view_bar::icon_action(ui, "external", 28.0, t!("Ouvrir sur GitHub", "Open on GitHub")).clicked() {
                        act = Some(PrAct::Web(d.number));
                    }
                    if crate::view_bar::icon_action(ui, "refresh", 28.0, t!("Recharger la pull request", "Reload the pull request")).clicked() {
                        act = Some(PrAct::Select(d.number));
                    }
                    if crate::features::on(crate::features::Feature::Claude)
                        && ui
                        .add_enabled(!p.ai.loading, egui::Button::new(t!("Revue IA", "AI review")))
                        .on_hover_text(t!("Claude relit la PR et propose des remarques sous les lignes : tu gardes, modifies ou écartes chacune, rien n'est publié sans toi", "Claude reads over the PR and suggests remarks under the lines: you keep, edit or drop each one, nothing is published without you"))
                        .clicked()
                    {
                        act = Some(PrAct::AiReview);
                        p.section = PrSection::Files;
                    }
                    if crate::features::on(crate::features::Feature::Claude)
                        && ui
                            .button(t!("Expliquer", "Explain"))
                            .on_hover_text(t!("Claude explique les changements de la PR, idée par idée, dans l'onglet Claude", "Claude explains the changes of the PR, idea by idea, in the Claude tab"))
                            .clicked()
                    {
                        act = Some(PrAct::Explain);
                    }
                    if checked_out {
                        ui.label(RichText::new(t!("✔ branche active", "✔ current branch")).color(ok())).on_hover_text(t!("Les commentaires sur les lignes sont aussi dans l'éditeur", "The comments on the lines are in the editor too"));
                    } else if ui
                        .add_enabled(!p.busy, filled_button("Checkout", accent))
                        .on_hover_text(t!("gh pr checkout : prendre la branche de la PR pour la modifier, appliquer les suggestions et voir les commentaires dans l'éditeur", "gh pr checkout: take the branch of the PR to change it, apply the suggestions and see the comments in the editor"))
                        .clicked()
                    {
                        act = Some(PrAct::Checkout(d.number));
                    }
                };
                if narrow {
                    title(ui);
                    ui.horizontal(|ui| ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| actions(ui)));
                } else {
                    ui.horizontal_top(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 28.0), egui::Layout::right_to_left(egui::Align::Center), |ui| actions(ui));
                            ui.add_space(16.0);
                            ui.with_layout(egui::Layout::top_down(egui::Align::Min), title);
                        });
                    });
                }
                ui.add_space(4.0);
                // who wants to merge what, on its own line (wrapped when narrow), then the actions:
                // on one line they ran over the branch names
                // like GitHub: the state in a full pill, « bob wants to merge 2 commits into [17.0] from [17.0-fix] »
                ui.horizontal_wrapped(|ui| {
                    let (label, color) = state_badge(&d.state, d.is_draft);
                    state_pill(ui, label, color);
                    ui.add_space(4.0);
                    ui.label(RichText::new(&d.author).strong());
                    let n = d.commits.len();
                    let wants = if n == 1 { t!("veut fusionner 1 commit dans", "wants to merge 1 commit into").to_string() } else { tf!("veut fusionner {n} commits dans", "wants to merge {n} commits into") };
                    ui.label(RichText::new(wants).weak());
                    branch_pill(ui, &d.base);
                    ui.label(RichText::new(t!("depuis", "from")).weak());
                    if branch_pill(ui, &d.head).on_hover_text(t!("Clic : copier le nom de la branche", "Click: copy the name of the branch")).clicked() {
                        ui.ctx().copy_text(d.head.clone());
                        act = Some(PrAct::Copied(d.head.clone()));
                    }
                });
                ui.add_space(6.0);
                ui.add_space(4.0);
                let open_threads = d.threads.iter().filter(|t| !t.resolved).count();
                // the tabs as on GitHub: underlined when chosen, their count in a pill
                let n_files = p.files.diff.as_ref().map_or(0, |x| x.files.len());
                let tabs = [
                    (PrSection::Conversation, "Conversation", d.comments.len() + d.threads.len(), (open_threads > 0).then(|| tf!("{open_threads} conversation(s) à traiter", "{open_threads} conversation(s) to handle"))),
                    (PrSection::Commits, "Commits", d.commits.len(), None),
                    (PrSection::Files, t!("Fichiers", "Files"), n_files, None),
                ];
                let line_y = ui
                    .horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        for (section, label, count, tip) in tabs {
                            let r = pr_tab(ui, label, count, p.section == section, open_threads > 0 && section == PrSection::Conversation, accent);
                            let r = match tip {
                                Some(t) => r.on_hover_text(t),
                                None => r,
                            };
                            if r.clicked() {
                                p.section = section;
                            }
                        }
                    })
                    .response
                    .rect
                    .bottom();
                let stroke = egui::Stroke::new(1.0_f32, ui.visuals().widgets.noninteractive.bg_stroke.color);
                ui.painter().hline(ui.max_rect().x_range(), line_y, stroke);
                ui.add_space(6.0);
                match p.section {
                    PrSection::Conversation => {
                        // reviewers and assignees on the right, like on GitHub
                        egui::Panel::right("pr_side").frame(crate::app::work_side(ui)).resizable(true).default_size(230.0).size_range(170.0..=420.0).show(ui, |ui| {
                            egui::ScrollArea::vertical().id_salt("pr_side_scroll").auto_shrink([false, false]).show(ui, |ui| {
                                side_info(ui, d, &mut act);
                            });
                        });
                        // like GitHub: everything that happened, oldest first, on a line; then whether it
                        // can be merged, and the field to write
                        // in its own panel: a scroll area alone would go on under the column on the right (its
                        // bar over it), and room between them
                        egui::CentralPanel::default().frame(egui::Frame::NONE.inner_margin(egui::Margin { right: 12, ..Default::default() })).show(ui, |ui| {
                            egui::ScrollArea::vertical().id_salt("pr_conv").auto_shrink([false, false]).show(ui, |ui| {
                                ui.set_max_width(ui.available_width());
                                ui.add_space(4.0);
                                let resolved = d.threads.len() - open_threads;
                                if resolved > 0 {
                                    ui.checkbox(&mut p.show_resolved, RichText::new(tf!("afficher les {resolved} conversation(s) résolue(s)", "show the {resolved} resolved conversation(s)")).small());
                                }
                                if open_threads > 0 && crate::features::on(crate::features::Feature::Claude) {
                                    to_claude_bar(ui, d, &mut p.to_claude, checked_out, accent, &mut act);
                                }
                                let neutral = ui.visuals().text_color();
                                for (date, ev) in timeline(d, p.show_resolved) {
                                    match ev {
                                        Event::Opened => {
                                            comment_block(ui, &d.author, &date, None, |ui| {
                                                if d.body.trim().is_empty() {
                                                    ui.label(RichText::new(t!("Pas de description.", "No description.")).weak().italics());
                                                } else {
                                                    super::md::remote_viewer().show(ui, cache, &super::md::remote(&d.body));
                                                }
                                            });
                                        }
                                        Event::Comment(k) => {
                                            let c = &d.comments[k];
                                            let review = match c.state.as_str() {
                                                "APPROVED" => Some((t!("a approuvé ces changements", "approved these changes"), ok(), "✔")),
                                                "CHANGES_REQUESTED" => Some((t!("a demandé des changements", "requested changes"), err(), "✖")),
                                                _ => None,
                                            };
                                            if c.body.trim().is_empty() {
                                                let (t, color, icon) = review.unwrap_or((t!("a fait une revue", "reviewed"), neutral, "👁"));
                                                tracking(ui, icon, color, &c.author.login, &date, t);
                                            } else {
                                                comment_block(ui, &c.author.login, &date, review.map(|(t, c, _)| (t, c)), |ui| {
                                                    super::md::remote_viewer().show(ui, cache, &super::md::remote(&c.body));
                                                });
                                            }
                                        }
                                        Event::Thread(k) => {
                                            let t = &d.threads[k];
                                            ui.add_space(8.0);
                                            ui.horizontal_top(|ui| {
                                                // ticked: handled by Claude (« Envoyer à Claude »)
                                                if !t.resolved && crate::features::on(crate::features::Feature::Claude) {
                                                    to_claude_tick(ui, &mut p.to_claude, &t.id);
                                                }
                                                ui.vertical(|ui| {
                                                    thread_ui(ui, t, cache, &p.applied, &p.shifts, checked_out, accent, false, p.busy, &mut act);
                                                    if crate::features::on(crate::features::Feature::Claude) && explain_button(ui) {
                                                        act = Some(PrAct::ExplainThread(t.id.clone()));
                                                    }
                                                });
                                            });
                                        }
                                        Event::Push { author, commits } => {
                                            // one line per commit, as on GitHub: its title, its short hash on the right
                                            for &k in &commits {
                                                let c = &d.commits[k];
                                                if push_row(ui, c, &author, &date) {
                                                    act = Some(PrAct::Commit(c.oid.clone()));
                                                    p.section = PrSection::Commits;
                                                }
                                            }
                                        }
                                    }
                                }
                                // my review, then what it takes to merge it
                                review_row(ui, d, p.busy, &mut act);
                                ui.add_space(12.0);
                                merge_box(ui, d, &mut p.merge_method, &mut p.delete_branch, &mut p.all_checks, p.busy, accent, &mut act);
                                ui.add_space(20.0);
                            });
                        });
                    }
                    PrSection::Commits => {
                        // the commits on top, the changes of the one chosen below
                        let avail = ui.available_height();
                        egui::Panel::top("pr_commit_list")
                            .frame(crate::app::work_side(ui))
                            .resizable(true)
                            .default_size((avail * 0.3).max(90.0))
                            .size_range(60.0..=(avail - 120.0).max(80.0))
                            .show(ui, |ui| {
                                egui::ScrollArea::vertical().id_salt("pr_commits").auto_shrink([false, false]).show(ui, |ui| {
                                    ui.spacing_mut().item_spacing.y = 0.0;
                                    for c in d.commits.iter().rev() {
                                        let r = commit_row(ui, c, p.commit.as_deref() == Some(c.oid.as_str()), accent);
                                        if r.double_clicked() {
                                            act = Some(PrAct::CommitInGit(c.oid.clone()));
                                        } else if r.clicked() {
                                            act = Some(PrAct::Commit(c.oid.clone()));
                                        }
                                        r.right_menu(|ui| {
                                            if ui.button(t!("Voir dans la vue Git", "Show in the Git view")).clicked() {
                                                act = Some(PrAct::CommitInGit(c.oid.clone()));
                                                ui.close();
                                            }
                                            if ui.button(t!("Copier le hash", "Copy the hash")).clicked() {
                                                ui.ctx().copy_text(c.oid.clone());
                                                act = Some(PrAct::Copied(c.oid[..c.oid.len().min(8)].to_string()));
                                                ui.close();
                                            }
                                        });
                                    }
                                });
                            });
                        egui::CentralPanel::default().frame(egui::Frame::NONE.inner_margin(egui::Margin { top: 6, ..Default::default() })).show(ui, |ui| {
                            let Some(sha) = &p.commit else {
                                ui.add_space(20.0);
                                ui.vertical_centered(|ui| ui.label(RichText::new(t!("Choisis un commit : ses changements à lui seul s'affichent ici", "Choose a commit: its changes alone show here")).weak()));
                                return;
                            };
                            let commit = d.commits.iter().find(|c| &c.oid == sha);
                            let headline = commit.map_or("", |c| c.message_headline.as_str());
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new(&sha[..sha.len().min(8)]).monospace().color(accent));
                                ui.label(RichText::new(headline).strong());
                                if let Some(c) = commit {
                                    ui.label(RichText::new(format!("{} · {}", c.author(), ago(&c.committed_date))).small().weak());
                                }
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if ui.button(t!("Voir dans la vue Git ↗", "Show in the Git view ↗")).on_hover_text(t!("Le commit sélectionné dans le graphe de la vue Git (aussi : double-clic dans la liste)", "The commit selected in the graph of the Git view (also: double-click in the list)")).clicked() {
                                        act = Some(PrAct::CommitInGit(sha.clone()));
                                    }
                                });
                            });
                            // the whole message, not only its first line
                            if let Some(body) = commit.map(|c| c.message_body.trim()).filter(|b| !b.is_empty()) {
                                egui::Frame::NONE.fill(ui.visuals().faint_bg_color).corner_radius(4.0).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    egui::ScrollArea::vertical().id_salt(("pr_commit_body", sha)).max_height(180.0).show(ui, |ui| {
                                        ui.add(egui::Label::new(RichText::new(body).monospace().size(12.5)).wrap());
                                    });
                                });
                                ui.add_space(4.0);
                            }
                            if let Some(DiffClick::File(i, _) | DiffClick::Line(i) | DiffClick::Hunk(i, _) | DiffClick::Lines(i, _)) = diff_area(ui, "pr_commit", &mut p.commit_diff, &d.threads, None, None, &mut act) {
                                if let Some(diff) = &p.commit_diff.diff {
                                    if let Some(path) = history::file_at(&diff.text, i) {
                                        act = Some(PrAct::Open(path, history::target_line(&diff.lines, i)));
                                    }
                                }
                            }
                        });
                    }
                    PrSection::Files => {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(t!("Double-clic sur une ligne pour la commenter", "Double-click a line to comment on it")).small().weak());
                            if let Some(diff) = &p.files.diff {
                                let seen = diff.files.iter().filter(|f| d.viewed.contains(&f.path)).count();
                                ui.label(RichText::new(tf!("· {seen}/{} vu(s)", "· {seen}/{} viewed", diff.files.len())).small().weak())
                                    .on_hover_text(t!("Coche un fichier à gauche quand tu l'as relu : il se replie et GitHub s'en souvient", "Tick a file on the left once you read it: it folds and GitHub remembers it"));
                            }
                            let resolved = d.threads.iter().filter(|t| t.resolved).count();
                            if resolved > 0 {
                                ui.checkbox(&mut p.show_resolved, RichText::new(tf!("afficher les {resolved} conversation(s) résolue(s)", "show the {resolved} resolved conversation(s)")).small());
                            }
                        });
                        // the AI review: its state and buttons, the remarks off the diff
                        let ai_rows = p.ai.rows(p.files.diff.as_ref());
                        let mut ai_act = None;
                        let (busy, mut publish) = (p.busy, false);
                        ai_review::review_bar(ui, cache, &mut p.ai, &ai_rows, accent, &mut ai_act, |ui, kept| {
                            let label = tf!("Publier les {kept} gardée(s) sur GitHub", "Publish the {kept} kept on GitHub");
                            let tip = t!("Une seule revue GitHub (commentaire, sans approuver ni demander de changements) ; les remarques hors du diff vont dans son message", "A single GitHub review (comment, without approving or requesting changes); the remarks outside the diff go in its message");
                            publish = ui.add_enabled(kept > 0 && !busy, filled_button(label, accent)).on_hover_text(tip).clicked();
                        });
                        // the conversations under the lines they are about, like on GitHub
                        let mut at: HashMap<usize, Vec<usize>> = HashMap::new();
                        if let Some(diff) = &p.files.diff {
                            for (k, t) in d.threads.iter().enumerate().filter(|(_, t)| p.show_resolved || !t.resolved) {
                                if let Some(i) = thread_row(diff, t) {
                                    at.entry(i).or_default().push(k);
                                }
                            }
                        }
                        let mut ai_at: HashMap<usize, Vec<usize>> = HashMap::new();
                        for (k, row) in ai_rows.iter().enumerate() {
                            if let Some(i) = row {
                                ai_at.entry(*i).or_default().push(k);
                            }
                        }
                        let lines: HashSet<usize> = at.keys().chain(ai_at.keys()).copied().collect();
                        let (applied, shifts, ai_notes, to_claude, busy) = (&p.applied, &p.shifts, &mut p.ai.notes, &mut p.to_claude, p.busy);
                        let mut line_act = None;
                        let mut show = |ui: &mut egui::Ui, i: usize| {
                            for &k in at.get(&i).map_or(&[][..], |v| &v[..]) {
                                let t = &d.threads[k];
                                if !t.resolved && crate::features::on(crate::features::Feature::Claude) {
                                    to_claude_tick(ui, to_claude, &t.id);
                                }
                                thread_ui(ui, t, cache, applied, shifts, checked_out, accent, true, busy, &mut line_act);
                                if crate::features::on(crate::features::Feature::Claude) && explain_button(ui) {
                                    line_act = Some(PrAct::ExplainThread(t.id.clone()));
                                }
                            }
                            for &k in ai_at.get(&i).map_or(&[][..], |v| &v[..]) {
                                ai_review::note_card(ui, cache, k, &mut ai_notes[k], true, accent, &mut ai_act);
                            }
                        };
                        let notes = history::Notes { at: &lines, show: &mut show };
                        let clicked = diff_area(ui, "pr_files", &mut p.files, &d.threads, Some(notes), Some(&d.viewed), &mut act);
                        if line_act.is_some() {
                            act = line_act;
                        }
                        match clicked {
                            // reading here: a double click opens the file there (writing is on GitHub)
                            Some(DiffClick::File(i, _) | DiffClick::Hunk(i, _) | DiffClick::Lines(i, _) | DiffClick::Line(i)) => {
                                if let Some(diff) = &p.files.diff {
                                    if let Some(path) = history::file_at(&diff.text, i) {
                                        act = Some(PrAct::Open(path, history::target_line(&diff.lines, i)));
                                    }
                                }
                            }
                            None => {}
                        }
                        if publish {
                            act = Some(PrAct::AiPublish);
                        }
                        if let Some(a) = ai_act {
                            act = Some(PrAct::Ai(a));
                        }
                    }
                }
            });
        }

        self.pulls_act(act);
    }

    fn pulls_act(&mut self, act: Option<PrAct>) {
        // a repository chosen: also when none could be read yet
        if let Some(PrAct::Repo(r)) = act {
            self.load_prs(Some(r));
            return;
        }
        let Some(repo) = self.pr.repo.clone() else {
            if matches!(act, Some(PrAct::Reload)) {
                self.pulls_load();
            }
            return;
        };
        let n = self.pr.selected.unwrap_or(0);
        match act {
            Some(PrAct::Reload) => self.load_prs(Some(repo)),
            Some(PrAct::Login) => self.install_type("gh auth login", true),
            // done above
            Some(PrAct::Repo(_)) => {}
            Some(PrAct::Select(n)) => self.load_pr(n),
            Some(PrAct::Checkout(n)) => {
                self.set_status(format!("gh pr checkout {n}…"));
                self.pr_job(tf!("Checkout de la PR #{n}", "Checkout of PR #{n}"), None, None, move || github::checkout(&repo, n));
            }
            Some(PrAct::Web(n)) => self.pr_job(t!("Ouvrir sur GitHub", "Open on GitHub").into(), None, None, move || github::open_web(&repo, n)),
            Some(PrAct::Commit(sha)) => {
                self.pr.commit = Some(sha.clone());
                self.pr.commit_diff = PrDiff { loading: true, ..Default::default() };
                self.jobs.spawn(move || JobResult::PrCommitDiff(sha.clone(), github::commit_diff(&repo, &sha)));
            }
            Some(PrAct::CommitInGit(sha)) => self.pr_commit_in_git(repo, n, sha),
            Some(PrAct::Open(path, line)) => self.pr_open_file(&path, line),
            Some(PrAct::Apply { id, path, start, end, text }) => self.apply_suggestion(id, &path, start, end, &text),
            Some(PrAct::AiReview) => {
                if let Some(Ok(d)) = self.pr.detail.clone() {
                    self.ai_review_pr(repo, &d);
                }
            }
            Some(PrAct::AiPublish) => {
                let Some(Ok(d)) = &self.pr.detail else { return };
                let commit = d.head_oid.clone();
                // on a line of the diff: a comment there; else in the message of the review
                let rows = self.pr.ai.rows(self.pr.files.diff.as_ref());
                let (mut on_lines, mut general) = (Vec::new(), Vec::new());
                for (a, row) in self.pr.ai.notes.iter().zip(&rows).filter(|(a, _)| a.keep) {
                    let (note, body) = (&a.note, a.note.body.trim().to_string());
                    if row.is_some() {
                        on_lines.push((note.path.clone(), note.line, note.side.clone(), body));
                    } else if note.path.is_empty() {
                        general.push(body);
                    } else if note.line > 0 {
                        general.push(format!("**`{}:{}`** — {body}", note.path, note.line));
                    } else {
                        general.push(format!("**`{}`** — {body}", note.path));
                    }
                }
                let count = on_lines.len() + general.len();
                let body = general.join("\n\n");
                self.pr_job(tf!("Revue publiée ({count} remarque(s))", "Review published ({count} remark(s))"), Some(n), Some(DRAFT_AI.into()), move || github::review(&repo, n, &commit, &body, &on_lines));
            }
            Some(PrAct::Ai(ai_review::NoteAct::Ask(k))) => self.ai_ask(true, k),
            Some(PrAct::Ai(ai_review::NoteAct::Next(kind))) => match self.pr.ai.next_of(&kind, self.pr.files.diff.as_ref()) {
                Some((Some(row), _, _)) => {
                    // its file unfolded, the diff of the files scrolled to it
                    if let Some(f) = self.pr.files.diff.as_ref().and_then(|d| d.files.iter().rev().find(|f| f.start <= row)) {
                        self.pr.files.collapsed.remove(&f.start);
                    }
                    self.pr.files.jump = Some(history::FileJump::Line(row));
                    self.pr.section = PrSection::Files;
                }
                Some((None, path, line)) => self.pr_open_file(&path, line),
                None => {}
            },
            Some(PrAct::Ai(a)) => {
                if let Some((path, line)) = self.pr.ai.apply(a) {
                    self.pr_open_file(&path, line);
                }
            }
            Some(PrAct::Gh { label, cmds, draft }) => self.pr_job(label, Some(n), draft, move || github::run_all(&repo, &cmds)),
            Some(PrAct::Ask { title, msg, yes, label, cmds }) => self.confirm = Some(Confirm::Gh { title, msg, yes, label, repo, cmds, n }),
            Some(PrAct::Viewed(path, yes)) => {
                let Some(Ok(d)) = &mut self.pr.detail else { return };
                if yes {
                    d.viewed.insert(path.clone());
                } else {
                    d.viewed.remove(&path);
                }
                let id = d.id.clone();
                self.pr_job(t!("Fichier vu", "File viewed").into(), None, None, move || github::set_viewed(&repo, &id, &path, yes));
            }
            Some(PrAct::Log(name, job)) => {
                self.set_status(tf!("Log de {name}…", "Log of {name}…"));
                self.jobs.spawn(move || JobResult::PrLog(name, github::job_log(&repo, job)));
            }
            Some(PrAct::FixLog(name, job)) => {
                let Some(Ok(d)) = &self.pr.detail else { return };
                let (n, head) = (d.number, d.head.clone());
                self.set_status(tf!("Log de {name} pour Claude…", "Log of {name} for Claude…"));
                self.jobs.spawn(move || {
                    let r = github::job_log(&repo, job);
                    JobResult::PrLogClaude(repo, format!("{name}\u{1f}{n}\u{1f}{head}"), r)
                });
            }
            Some(PrAct::Copied(what)) => self.set_status(tf!("Copié : {what}", "Copied: {what}")),
            Some(PrAct::ToClaude) => self.pr_to_claude(repo),
            Some(PrAct::Explain) => {
                if let Some(Ok(d)) = self.pr.detail.clone() {
                    self.explain_pr(repo, &d);
                }
            }
            Some(PrAct::ExplainThread(id)) => {
                if let Some(Ok(d)) = self.pr.detail.clone() {
                    self.explain_thread(repo, &d, &id);
                }
            }
            Some(PrAct::Reply(id, body)) => {
                let draft = format!("reply:{id}");
                self.pr_job(t!("Réponse envoyée", "Reply sent").into(), Some(n), Some(draft), move || github::reply(&repo, &id, &body));
            }
            Some(PrAct::Resolve(id, yes)) => {
                let label = if yes { t!("Conversation résolue", "Conversation resolved") } else { t!("Conversation rouverte", "Conversation reopened") };
                self.pr_job(label.into(), Some(n), None, move || github::resolve(&repo, &id, yes));
            }
            None => {}
        }
    }

    pub(super) fn pr_job(&mut self, label: String, reload: Option<u64>, draft: Option<String>, f: impl FnOnce() -> Result<String, String> + Send + 'static) {
        self.pr.busy = true;
        self.jobs.spawn(move || JobResult::PrOp { label, result: f(), reload, draft });
    }

    fn pr_open_file(&mut self, rel: &str, line: usize) {
        let Some(repo) = self.pr.repo.clone() else { return };
        let Some(path) = crate::os::inside_repo(&repo, rel) else {
            self.set_status(tf!("« {rel} » n'est pas un fichier du dépôt", "“{rel}” is not a file of the repository"));
            return;
        };
        if !path.is_file() {
            self.set_status(tf!("« {rel} » n'est pas dans tes fichiers (Checkout de la PR ?)", "“{rel}” is not in your files (Checkout of the PR?)"));
            return;
        }
        if self.open_path(path) {
            if let Some(d) = self.docs.get_mut(self.active) {
                d.goto_line(line.saturating_sub(1), 0);
            }
            self.pending_focus = true;
        }
    }

    /// Replaces lines `start..=end` (1-based, as on GitHub) of `rel` with the suggestion, in the
    /// editor (Ctrl+Z undoes it), then saves the file.
    fn apply_suggestion(&mut self, id: String, rel: &str, start: usize, end: usize, text: &str) {
        let Some(repo) = self.pr.repo.clone() else { return };
        // the path comes from a review comment: a link or a path leading out of the repository
        // would read and then write a file outside it
        let Some(path) = crate::os::inside_repo(&repo, rel) else {
            self.set_error(tf!("Suggestion refusée : « {rel} » n'est pas un fichier du dépôt", "Suggestion refused: “{rel}” is not a file of the repository"));
            return;
        };
        let back = self.docs.get(self.active).map(|d| d.uid);
        let Some(i) = self.docs.iter().position(|d| d.path.as_ref() == Some(&path)).or_else(|| self.open_path(path.clone()).then_some(self.active)) else {
            self.set_error(tf!("Impossible d'ouvrir {rel}", "Cannot open {rel}"));
            return;
        };
        // the suggestions applied above in the file moved the lines
        let shift: isize = self.pr.shifts.get(rel).map_or(0, |v| v.iter().filter(|(l, _)| *l < start).map(|(_, d)| d).sum());
        let d = &mut self.docs[i];
        let was_dirty = d.is_dirty();
        let (s0, e0) = ((start as isize - 1 + shift).max(0) as usize, (end as isize - 1 + shift).max(0) as usize);
        let n = d.rope.len_lines();
        if e0 >= n {
            self.set_status(tf!("{rel} n'a plus la ligne {end} : fichier changé depuis le commentaire ?", "{rel} no longer has line {end}: file changed since the comment?"));
            return;
        }
        let a = d.rope.line_to_char(s0);
        let (b, newline) = if e0 + 1 < n { (d.rope.line_to_char(e0 + 1), true) } else { (d.rope.len_chars(), false) };
        let repl = if text.is_empty() || !newline { text.to_string() } else { format!("{text}\n") };
        d.replace_range(a, b, &repl);
        d.sels = vec![Sel::cursor(a)];
        d.scroll_to_cursor = true;
        let added = if text.is_empty() { 0 } else { text.split('\n').count() as isize };
        self.pr.shifts.entry(rel.to_string()).or_default().push((end, added - (end - start + 1) as isize));
        self.pr.applied.insert(id);
        let saved = !was_dirty && self.save(i);
        self.set_status(if saved {
            tf!("Suggestion appliquée et enregistrée : {rel}:{start} — à committer (Ctrl+Z dans le fichier pour l'annuler)", "Suggestion applied and saved: {rel}:{start} — to commit (Ctrl+Z in the file to undo it)")
        } else {
            tf!("Suggestion appliquée dans {rel}:{start} (non enregistré : le fichier avait d'autres modifications)", "Suggestion applied in {rel}:{start} (not saved: the file had other changes)")
        });
        if let Some(k) = back.and_then(|u| self.docs.iter().position(|d| d.uid == u)) {
            self.activate_tab(k);
        }
    }
}

/// Row of the diff a conversation is about: its last line, on its side of the file.
fn thread_row(diff: &HistoryDiff, t: &github::Thread) -> Option<usize> {
    ai_review::diff_row(diff, &t.path, t.line?, &t.side)
}

/// Files on the left (with their comments to deal with), every diff one under the other on the right.
/// `viewed`: the files I marked as viewed, with a box to tick before each (whole pull request only).
fn diff_area(ui: &mut egui::Ui, id: &str, pd: &mut PrDiff, threads: &[github::Thread], notes: Option<history::Notes>, viewed: Option<&HashSet<String>>, act: &mut Option<PrAct>) -> Option<DiffClick> {
    let Some(diff) = &pd.diff else {
        if pd.loading {
            spinner(ui);
        }
        return None;
    };
    egui::Panel::left(egui::Id::unique(id).with("files")).frame(crate::app::work_side(ui)).resizable(true).default_size(300.0).size_range(180.0..=600.0).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        // only the rows in sight (a big pull request has hundreds of files)
        egui::ScrollArea::vertical().id_salt((id, "files_scroll")).auto_shrink([false, false]).show_rows(ui, 24.0, diff.files.len(), |ui, range| {
            for (k, f) in diff.files.iter().enumerate().skip(range.start).take(range.len()) {
                let n = threads.iter().filter(|t| !t.resolved && t.path == f.path).count();
                let label = if n > 0 { format!("{}  💬{n}", f.path) } else { f.path.clone() };
                let row = |ui: &mut egui::Ui| super::git_view::file_row(ui, f.status, &label, Some((Some(f.adds as u32), Some(f.dels as u32))));
                let clicked = match viewed {
                    Some(v) => {
                        ui.horizontal(|ui| {
                            let mut seen = v.contains(&f.path);
                            if ui.checkbox(&mut seen, "").on_hover_text(t!("Vu : le fichier se replie et GitHub s'en souvient pour ta revue", "Viewed: the file folds and GitHub remembers it for your review")).changed() {
                                *act = Some(PrAct::Viewed(f.path.clone(), seen));
                                if seen {
                                    pd.collapsed.insert(f.start);
                                } else {
                                    pd.collapsed.remove(&f.start);
                                }
                            }
                            row(ui).clicked()
                        })
                        .inner
                    }
                    None => row(ui).clicked(),
                };
                if clicked {
                    pd.collapsed.remove(&f.start);
                    pd.jump = Some(history::FileJump::To(k));
                }
            }
        });
    });
    egui::CentralPanel::default()
        .frame(egui::Frame::NONE.inner_margin(egui::Margin { left: 6, ..Default::default() }))
        .show(ui, |ui| {
            let file_buttons: &[history::DiffButton] = &[(t!("Ouvrir", "Open"), t!("Ouvrir le fichier (tel qu'il est dans tes fichiers)", "Open the file (as it is in your files)"), DiffAct::Open)];
            let jump = pd.jump.take();
            history::stacked_diff_view(ui, &diff.lines, &diff.files, &mut pd.collapsed, id, &[], file_buttons, jump, notes)
        })
        .inner
}

/// Open, open on GitHub, checkout, copy the address or the number: menu of a pull request.
fn quick_menu(ui: &mut egui::Ui, n: u64, url: &str, in_list: bool, act: &mut Option<PrAct>) {
    let mut pick = |a: PrAct, ui: &mut egui::Ui| {
        *act = Some(a);
        ui.close();
    };
    if in_list && ui.button(t!("Ouvrir", "Open")).clicked() {
        pick(PrAct::Select(n), ui);
    }
    // in the open pull request they are buttons of its header
    if in_list {
        if ui.button(t!("Ouvrir sur GitHub", "Open on GitHub")).clicked() {
            pick(PrAct::Web(n), ui);
        }
        if ui.button("⤵ Checkout").clicked() {
            pick(PrAct::Checkout(n), ui);
        }
        ui.separator();
    }
    if !url.is_empty() && ui.button(t!("Copier le lien", "Copy the link")).clicked() {
        ui.ctx().copy_text(url.to_string());
        pick(PrAct::Copied(url.to_string()), ui);
    }
    if ui.button(tf!("Copier le numéro (#{n})", "Copy the number (#{n})")).clicked() {
        ui.ctx().copy_text(format!("#{n}"));
        pick(PrAct::Copied(format!("#{n}")), ui);
    }
}

/// On top of the conversation: the checks, whether it can be merged, and the buttons to merge,
/// update the branch, close, reopen, or move between draft and ready.
#[allow(clippy::too_many_arguments)]
fn merge_box(ui: &mut egui::Ui, d: &github::PrDetail, method: &mut usize, delete_branch: &mut bool, all_checks: &mut bool, busy: bool, accent: Color32, act: &mut Option<PrAct>) {
    use github::CheckState;
    let v = ui.visuals().clone();
    let n = d.number;
    let gh = |label: &str, more: &[&str], verb: &str| PrAct::Gh { label: label.into(), cmds: vec![github::pr_args(verb, n, more)], draft: None };
    // where it stands, as on GitHub: a big round icon, a title and what it means
    let base = &d.base;
    let purple = Color32::from_rgb(0x8a, 0x5c, 0xd8);
    let (icon, title, more, color) = match (d.state.as_str(), d.merge_state.as_str(), d.mergeable.as_str()) {
        ("MERGED", ..) => ("✔", t!("Fusionnée", "Merged").to_string(), String::new(), purple),
        ("CLOSED", ..) => ("✖", t!("Fermée sans être fusionnée", "Closed without being merged").to_string(), String::new(), err()),
        (_, _, "CONFLICTING") | (_, "DIRTY", _) => ("✖", tf!("Conflits avec {base}", "Conflicts with {base}"), t!("À résoudre avant de fusionner.", "To resolve before merging.").to_string(), err()),
        (_, "DRAFT", _) => ("●", t!("Brouillon", "Draft").to_string(), t!("Pas encore prête pour la revue.", "Not ready for review yet.").to_string(), Color32::GRAY),
        (_, "BEHIND", _) => ("●", tf!("En retard sur {base}", "Behind {base}"), t!("Mets la branche à jour.", "Update the branch.").to_string(), warn()),
        (_, "BLOCKED", _) if d.review_decision == "REVIEW_REQUIRED" => ("✖", t!("Revue requise", "Review required").to_string(), t!("Il faut au moins une approbation pour fusionner.", "At least one approval is needed to merge.").to_string(), err()),
        (_, "BLOCKED", _) => ("●", t!("Bloquée", "Blocked").to_string(), t!("Il manque des approbations ou des checks requis.", "Approvals or required checks are missing.").to_string(), warn()),
        (_, "UNSTABLE", _) => ("●", t!("Des checks ne passent pas", "Some checks fail").to_string(), t!("Elle peut quand même être fusionnée.", "It can still be merged.").to_string(), warn()),
        (_, "CLEAN" | "HAS_HOOKS", _) => ("✔", t!("Prête à fusionner", "Ready to merge").to_string(), t!("Rien ne bloque la fusion.", "Nothing blocks the merge.").to_string(), ok()),
        _ => ("●", t!("GitHub vérifie si elle peut être fusionnée…", "GitHub is checking whether it can be merged…").to_string(), t!("⟳ pour relire.", "⟳ to read again.").to_string(), v.weak_text_color()),
    };
    // the box in the color of where it stands: red blocked, orange something missing, green ready
    let (fill, edge) = if color == v.weak_text_color() || color == Color32::GRAY {
        (Color32::TRANSPARENT, v.widgets.noninteractive.bg_stroke.color)
    } else {
        (icons::mix(v.panel_fill, color, 0.06), icons::mix(v.panel_fill, color, 0.45))
    };
    egui::Frame::NONE
        .fill(fill)
        .stroke(egui::Stroke::new(1.0_f32, edge))
        .corner_radius(8.0)
        .inner_margin(egui::Margin::same(14))
        .outer_margin(egui::Margin { bottom: 8, ..Default::default() })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let review = match (d.state.as_str(), d.review_decision.as_str()) {
                ("OPEN", "APPROVED") => Some((t!("✔ Approuvée", "✔ Approved"), ok())),
                ("OPEN", "CHANGES_REQUESTED") => Some((t!("✖ Des changements sont demandés", "✖ Changes requested"), err())),
                _ => None,
            };
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(egui::vec2(28.0, 28.0), Sense::hover());
                ui.painter().circle_filled(rect.center(), 14.0, icons::mix(v.extreme_bg_color, color, 0.16));
                ui.painter().text(rect.center(), Align2::CENTER_CENTER, icon, egui::FontId::proportional(14.0), color);
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.label(RichText::new(title).size(15.0).strong());
                    ui.horizontal_wrapped(|ui| {
                        if !more.is_empty() {
                            ui.label(RichText::new(more).weak());
                        }
                        if let Some((t, c)) = review {
                            ui.label(RichText::new(t).color(c));
                        }
                    });
                });
            });
            ui.add_space(6.0);
            // the checks of the last commit
            if !d.checks.is_empty() {
                let count = |s: CheckState| d.checks.iter().filter(|c| c.state == s).count();
                let (fail, pending, pass) = (count(CheckState::Fail), count(CheckState::Pending), count(CheckState::Pass));
                let (icon, color) = if fail > 0 { ("✖", err()) } else if pending > 0 { ("◌", warn()) } else { ("✔", ok()) };
                let mut parts = Vec::new();
                if fail > 0 {
                    parts.push(tf!("{fail} en échec", "{fail} failing"));
                }
                if pending > 0 {
                    parts.push(tf!("{pending} en cours", "{pending} running"));
                }
                if pass > 0 {
                    parts.push(tf!("{pass} réussi(s)", "{pass} passed"));
                }
                ui.horizontal(|ui| {
                    let (rect, r) = ui.allocate_exact_size(egui::vec2(16.0, 20.0), Sense::click());
                    icons::paint_chevron(ui.painter(), rect.center(), *all_checks, v.weak_text_color());
                    if r.clicked() | ui.add(egui::Label::new(RichText::new(format!("{icon} Checks · {}", parts.join(" · "))).strong().color(color)).sense(Sense::click())).on_hover_text(t!("Voir tous les checks", "Show all the checks")).clicked() {
                        *all_checks = !*all_checks;
                    }
                    // the GitHub Actions runs with a failed job
                    let mut runs: Vec<u64> = d.checks.iter().filter(|c| c.state == CheckState::Fail).filter_map(|c| c.job()).map(|(r, _)| r).collect();
                    runs.sort();
                    runs.dedup();
                    if !runs.is_empty()
                        && ui
                            .add_enabled(!busy, egui::Button::new(t!("↻ Relancer les échecs", "↻ Rerun the failed ones")).small())
                            .on_hover_text(t!("gh run rerun --failed : relance les jobs GitHub Actions en échec", "gh run rerun --failed: runs the failed GitHub Actions jobs again"))
                            .clicked()
                    {
                        let cmds = runs.iter().map(|r| ["run", "rerun", &r.to_string(), "--failed"].iter().map(|s| s.to_string()).collect()).collect();
                        *act = Some(PrAct::Gh { label: t!("Checks relancés", "Checks rerun").into(), cmds, draft: None });
                    }
                });
                for c in d.checks.iter().filter(|c| *all_checks || c.state == CheckState::Fail) {
                    ui.horizontal(|ui| crate::view_bar::flat(ui, |ui| {
                        ui.add_space(22.0);
                        let (icon, color) = match c.state {
                            CheckState::Fail => ("✖", err()),
                            CheckState::Pending => ("◌", warn()),
                            CheckState::Pass => ("✔", ok()),
                            CheckState::Skip => ("–", Color32::GRAY),
                        };
                        ui.label(RichText::new(icon).color(color));
                        let name = if c.workflow.is_empty() { c.name.clone() } else { format!("{} / {}", c.workflow, c.name) };
                        ui.label(RichText::new(&name).small());
                        if !c.description.is_empty() {
                            ui.label(RichText::new(&c.description).small().weak());
                        }
                        if let Some((_, job)) = c.job() {
                            if ui.small_button("Logs").on_hover_text(t!("Ouvrir le log dans un onglet (les étapes en échec seulement s'il y en a)", "Open the log in a tab (only the failed steps if any)")).clicked() {
                                *act = Some(PrAct::Log(name.clone(), job));
                            }
                            if c.state == CheckState::Fail && crate::features::on(crate::features::Feature::Claude) && ui.small_button(t!("✳ Corriger avec Claude", "✳ Fix with Claude")).on_hover_text(t!("Claude reçoit la fin du log de ce check, cherche la cause et la corrige", "Claude gets the end of the log of this check, finds the cause and fixes it")).clicked() {
                                *act = Some(PrAct::FixLog(name.clone(), job));
                            }
                        }
                        if !c.url.is_empty() && crate::view_bar::icon_action(ui, "external", 22.0, t!("Ouvrir les détails dans le navigateur", "Open the details in the browser")).clicked() {
                            ui.ctx().open_url(egui::OpenUrl::new_tab(&c.url));
                        }
                    }));
                }
                ui.add_space(4.0);
            }
            let base = &d.base;
            match d.state.as_str() {
                "OPEN" => {
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        crate::view_bar::actions(ui);
                        if d.is_draft {
                            if ui.add_enabled(!busy, filled_button(t!("Prête pour la revue", "Ready for review"), accent)).on_hover_text("gh pr ready").clicked() {
                                *act = Some(gh(t!("Prête pour la revue", "Ready for review"), &[], "ready"));
                            }
                        } else {
                            let (m, fr, en) = MERGE_METHODS[*method];
                            let conflicts = d.mergeable == "CONFLICTING";
                            if ui.add_enabled(!busy && !conflicts, filled_button(t!("Fusionner", "Merge"), accent)).on_hover_text(format!("gh pr merge --{m}")).clicked() {
                                let gone = if *delete_branch { tf!("\nLa branche {} sera supprimée.", "\nThe branch {} will be deleted.", d.head) } else { String::new() };
                                *act = Some(PrAct::Ask {
                                    title: t!("Fusionner la pull request", "Merge the pull request").into(),
                                    msg: tf!("Fusionner #{n} « {} » dans {base} ({}) ?{gone}", "Merge #{n} “{}” into {base} ({})?{gone}", d.title, t!(fr, en)),
                                    yes: t!("Fusionner", "Merge").into(),
                                    label: tf!("Fusion de la PR #{n}", "Merge of PR #{n}"),
                                    cmds: vec![github::merge_args(n, m, *delete_branch)],
                                });
                            }
                            // GitHub merges it itself once the checks and reviews asked for pass
                            let waiting = d.checks.iter().any(|c| c.state == CheckState::Pending) || d.review_decision == "REVIEW_REQUIRED";
                            if waiting && ui.add_enabled(!busy && !conflicts, egui::Button::new(t!("Fusionner quand c'est prêt", "Merge when ready"))).on_hover_text(format!("gh pr merge --auto --{m} : GitHub fusionne dès que les checks et les revues demandées passent")).clicked() {
                                let mut cmd = github::merge_args(n, m, *delete_branch);
                                cmd.push("--auto".into());
                                *act = Some(PrAct::Ask {
                                    title: t!("Fusionner quand c'est prêt", "Merge when ready").into(),
                                    msg: tf!("GitHub fusionnera #{n} « {} » dans {base} ({}) dès que les checks et les revues demandées passent. D'accord ?", "GitHub will merge #{n} “{}” into {base} ({}) as soon as the checks and the reviews asked for pass. OK?", d.title, t!(fr, en)),
                                    yes: t!("Activer", "Turn on").into(),
                                    label: tf!("Fusion automatique de la PR #{n}", "Auto-merge of PR #{n}"),
                                    cmds: vec![cmd],
                                });
                            }
                            egui::ComboBox::from_id_salt("pr_merge_method").selected_text(t!(fr, en)).popup_style(crate::menu::style()).show_ui(ui, |ui| {
                                for (k, (_, fr, en)) in MERGE_METHODS.iter().enumerate() {
                                    ui.selectable_value(method, k, t!(*fr, *en));
                                }
                            });
                            ui.checkbox(delete_branch, t!("supprimer la branche", "delete the branch"));
                        }
                    });
                    // what is not about merging: plain text, on its own line
                    ui.horizontal_wrapped(|ui| {
                        crate::view_bar::actions(ui);
                        ui.spacing_mut().button_padding.x = 6.0;
                        ui.spacing_mut().item_spacing.x = 8.0;
                        ui.visuals_mut().widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
                        ui.visuals_mut().widgets.inactive.fg_stroke.color = v.weak_text_color();
                        ui.menu(t!("Mettre à jour la branche ▾", "Update the branch ▾"), |ui| {
                            if ui.button(tf!("Fusionner {base} dedans", "Merge {base} into it")).on_hover_text("gh pr update-branch").clicked() {
                                *act = Some(gh(t!("Branche mise à jour", "Branch updated"), &[], "update-branch"));
                                ui.close();
                            }
                            if ui.button(tf!("Rebaser sur {base}", "Rebase onto {base}")).on_hover_text("gh pr update-branch --rebase").clicked() {
                                *act = Some(PrAct::Ask {
                                    title: t!("Rebaser la branche", "Rebase the branch").into(),
                                    msg: tf!("Rejouer les commits de {} par-dessus {base} sur GitHub ?\nLa branche est réécrite : fais un pull --rebase (ou un nouveau checkout) ensuite.", "Replay the commits of {} on top of {base} on GitHub?\nThe branch is rewritten: pull --rebase (or checkout again) afterwards.", d.head),
                                    yes: t!("Rebaser", "Rebase").into(),
                                    label: t!("Branche rebasée", "Branch rebased").into(),
                                    cmds: vec![github::pr_args("update-branch", n, &["--rebase"])],
                                });
                                ui.close();
                            }
                        });
                        if !d.is_draft && ui.add_enabled(!busy, egui::Button::new(t!("Repasser en brouillon", "Back to draft"))).on_hover_text("gh pr ready --undo").clicked() {
                            *act = Some(gh(t!("Repassée en brouillon", "Back to draft"), &["--undo"], "ready"));
                        }
                        if ui.add_enabled(!busy, egui::Button::new(RichText::new(t!("Fermer", "Close")).color(err()))).clicked() {
                            *act = Some(PrAct::Ask {
                                title: t!("Fermer la pull request", "Close the pull request").into(),
                                msg: tf!("Fermer #{n} « {} » sans la fusionner ? Elle pourra être rouverte.", "Close #{n} “{}” without merging it? It can be reopened.", d.title),
                                yes: t!("Fermer", "Close").into(),
                                label: tf!("PR #{n} fermée", "PR #{n} closed"),
                                cmds: vec![github::pr_args("close", n, &[])],
                            });
                        }
                    });
                }
                "CLOSED" => {
                    if ui.add_enabled(!busy, egui::Button::new(t!("Rouvrir", "Reopen"))).clicked() {
                        *act = Some(gh(t!("PR rouverte", "PR reopened"), &[], "reopen"));
                    }
                }
                _ => {}
            }
        });
}

/// Reviewers, assignees and labels, as they are on GitHub; a reviewer asked for and a label added
/// from here (`gh pr edit`).
fn side_info(ui: &mut egui::Ui, d: &github::PrDetail, act: &mut Option<PrAct>) {
    // each part under a line, its title in small bold, as on GitHub
    let mut first = true;
    let mut title = |ui: &mut egui::Ui, text: &str| {
        if !std::mem::take(&mut first) {
            ui.add_space(10.0);
            ui.separator();
        }
        ui.add_space(4.0);
        ui.label(RichText::new(text).small().strong().color(ui.visuals().text_color()));
        ui.add_space(2.0);
    };
    // a list of logins, each with its state (a reviewer)
    let ok_c = ok();
    let people = |ui: &mut egui::Ui, list: &[(String, String)]| {
        if list.is_empty() {
            ui.label(RichText::new(t!("Personne", "Nobody")).weak());
        }
        for (who, state) in list {
            ui.horizontal(|ui| {
                avatar(ui, who.rsplit('/').next().unwrap_or(who), 18.0);
                ui.label(who);
                let (icon, color, tip) = match state.as_str() {
                    "APPROVED" => ("✔", ok_c, t!("A approuvé", "Approved")),
                    "CHANGES_REQUESTED" => ("✖", err(), t!("Demande des changements", "Requested changes")),
                    "COMMENTED" => ("💬", ui.visuals().weak_text_color(), t!("A commenté", "Commented")),
                    "DISMISSED" => ("⊘", ui.visuals().weak_text_color(), t!("Relecture écartée", "Review dismissed")),
                    "PENDING" => ("⏳", warn(), t!("Relecture demandée, en attente", "Review asked, waiting")),
                    _ => ("", ui.visuals().weak_text_color(), ""),
                };
                if !icon.is_empty() {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new(icon).color(color)).on_hover_text(tip);
                    });
                }
            });
        }
    };
    title(ui, t!("Relecteurs", "Reviewers"));
    people(ui, &d.reviewers);
    // the rules of the repository ask for an approval, none given yet
    if d.review_decision == "REVIEW_REQUIRED" && !d.reviewers.iter().any(|(_, s)| s == "APPROVED") {
        ui.label(RichText::new(t!("Relecture requise : une approbation avant de fusionner", "Review required: an approval before merging")).small().color(warn()));
    }
    let n = d.number;
    if let Some(who) = add_field(ui, ("pr_add_reviewer", n), t!("+ Demander à… (login)", "+ Ask… (login)")) {
        *act = Some(PrAct::Gh { label: tf!("Relecture demandée à {who}", "Review asked of {who}"), cmds: vec![github::pr_args("edit", n, &["--add-reviewer", &who])], draft: None });
    }
    title(ui, t!("Assignés", "Assignees"));
    let assignees: Vec<(String, String)> = d.assignees.iter().map(|a| (a.clone(), String::new())).collect();
    people(ui, &assignees);
    title(ui, t!("Labels", "Labels"));
    if d.labels.is_empty() {
        ui.label(RichText::new(t!("Aucun", "None")).weak());
    }
    ui.horizontal_wrapped(|ui| {
        for l in &d.labels {
            let r = ui.add(egui::Button::new(RichText::new(format!("{l}  ×")).small()).corner_radius(10.0));
            if r.on_hover_text(t!("Retirer ce label", "Take this label away")).clicked() {
                *act = Some(PrAct::Gh { label: tf!("Label {l} retiré", "Label {l} taken away"), cmds: vec![github::pr_args("edit", n, &["--remove-label", l])], draft: None });
            }
        }
    });
    if let Some(label) = add_field(ui, ("pr_add_label", n), t!("+ Ajouter un label", "+ Add a label")) {
        *act = Some(PrAct::Gh { label: tf!("Label {label} ajouté", "Label {label} added"), cmds: vec![github::pr_args("edit", n, &["--add-label", &label])], draft: None });
    }
}

/// A small field (its text kept by `key`): what was written, once Enter is pressed.
fn add_field(ui: &mut egui::Ui, key: (&str, u64), hint: &str) -> Option<String> {
    let id = egui::Id::unique("pr_side_field").with(key);
    let mut text = ui.data(|d| d.get_temp::<String>(id).unwrap_or_default());
    let r = ui.add(egui::TextEdit::singleline(&mut text).hint_text(hint).desired_width(f32::INFINITY));
    let done = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && !text.trim().is_empty();
    let out = done.then(|| text.trim().to_string());
    if done {
        text.clear();
    }
    ui.data_mut(|d| d.insert_temp(id, text));
    out
}

/// A title as a commit of the Git view: its kind, its zone, what it does.
fn title_job(title: &str, fg: Color32, weak: Color32) -> egui::text::LayoutJob {
    let font = egui::FontId::proportional(13.0);
    let (kind, zone, rest) = history::subject_parts(title);
    let mut job = egui::text::LayoutJob::default();
    if let Some(k) = kind {
        let (word, color) = history::kind_word(k, weak);
        job.append(&word, 0.0, egui::TextFormat::simple(font.clone(), color));
    }
    let gap = |job: &egui::text::LayoutJob| if job.text.is_empty() { 0.0 } else { 8.0 };
    if let Some(z) = zone {
        let g = gap(&job);
        job.append(z, g, egui::TextFormat::simple(icons::semibold(13.0), fg));
    }
    let g = gap(&job);
    job.append(rest, g, egui::TextFormat::simple(font, fg));
    job
}

/// A pull request in the list (as in Atom): the author's initials, the title on up to two lines,
/// then number, branch and age; on the right the state of the checks and of the review.
fn pr_row(ui: &mut egui::Ui, pr: &github::PrSummary, selected: bool) -> egui::Response {
    let v = ui.visuals().clone();
    let (fg, weak) = (v.text_color(), v.weak_text_color());
    let width = ui.available_width();
    let mut job = title_job(&pr.title, fg, weak);
    job.wrap = egui::text::TextWrapping { max_width: (width - 32.0).max(40.0), max_rows: 2, break_anywhere: false, overflow_character: Some('…') };
    let title = ui.fonts_mut(|f| f.layout_job(job));
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, title.size().y + 34.0), Sense::click());
    if selected || resp.hovered() {
        ui.painter().rect_filled(rect, 0.0, if selected { v.widgets.hovered.weak_bg_fill } else { v.widgets.hovered.weak_bg_fill.gamma_multiply(0.5) });
    }
    let mut info = format!("#{} · {} · {}", pr.number, pr.author.login, ago(&pr.updated_at));
    if pr.is_draft {
        info.push_str(t!(" · brouillon", " · draft"));
    }
    let info = crate::history::elided(ui, &info, egui::FontId::proportional(12.0), weak, width - 32.0);
    let x = rect.left() + 16.0;
    ui.painter().galley(egui::pos2(x, rect.bottom() - 8.0 - info.size().y).round(), info, weak);
    ui.painter().galley(egui::pos2(x, rect.top() + 8.0).round(), title, fg);
    let mut tip = format!("{}\n{} · {} → {}", pr.title, pr.author.login, pr.head_ref_name, pr.base_ref_name);
    let review = match pr.review_decision.as_deref() {
        Some("APPROVED") => Some(t!("Approuvée", "Approved")),
        Some("CHANGES_REQUESTED") => Some(t!("Des changements sont demandés", "Changes requested")),
        Some("REVIEW_REQUIRED") => Some(t!("Revue demandée", "Review requested")),
        _ => None,
    };
    if let Some(t) = review {
        tip.push_str(&format!("\n{t}"));
    }
    resp.on_hover_text(tip)
}

/// A commit of the pull request: hash, message, author and date.
fn commit_row(ui: &mut egui::Ui, c: &github::Commit, selected: bool, accent: Color32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 26.0), Sense::click());
    let v = ui.visuals();
    if selected {
        ui.painter().rect_filled(rect, 4.0, v.selection.bg_fill);
    } else if resp.hovered() {
        ui.painter().rect_filled(rect, 4.0, v.widgets.hovered.weak_bg_fill);
    }
    let pt = ui.painter().with_clip_rect(rect);
    let cy = rect.center().y;
    let r = pt.text(egui::pos2(rect.left() + 8.0, cy), Align2::LEFT_CENTER, &c.oid[..c.oid.len().min(8)], egui::FontId::monospace(12.0), accent);
    let right = pt.text(
        egui::pos2(rect.right() - 8.0, cy),
        Align2::RIGHT_CENTER,
        format!("{} · {}", c.author(), ago(&c.committed_date)),
        egui::FontId::proportional(12.0),
        v.weak_text_color(),
    );
    pt.with_clip_rect(egui::Rect::from_min_max(rect.min, egui::pos2(right.left() - 10.0, rect.bottom()))).text(
        egui::pos2(r.right() + 12.0, cy),
        Align2::LEFT_CENTER,
        &c.message_headline,
        egui::FontId::proportional(13.5),
        v.strong_text_color(),
    );
    let full = if c.message_body.trim().is_empty() { c.message_headline.clone() } else { format!("{}\n\n{}", c.message_headline, c.message_body.trim()) };
    resp.on_hover_text(format!("{full}\n\n{}", t!("Clic : ses changements · double-clic : dans la vue Git", "Click: its changes · double-click: in the Git view")))
}

/// The tag at the start of a title (« [FIX] », « [IMP] »…, as in the commits of Florm) and its color:
/// red a fix, the accent an improvement, green an addition, orange the others.
fn title_tag(title: &str, accent: Color32) -> Option<(&str, Color32)> {
    let end = title.find(']').filter(|_| title.starts_with('['))?;
    let tag = &title[..=end];
    let word = tag[1..end].trim().to_uppercase();
    if word.is_empty() || word.len() > 8 || !word.chars().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    let color = match word.as_str() {
        "FIX" => err(),
        "IMP" | "PERF" => accent,
        "ADD" => ok(),
        _ => warn(),
    };
    Some((tag, color))
}

pub(super) fn state_badge(state: &str, draft: bool) -> (&'static str, Color32) {
    match state {
        _ if draft && state == "OPEN" => (t!("Brouillon", "Draft"), Color32::GRAY),
        "OPEN" => (t!("Ouverte", "Open"), ok()),
        "MERGED" => (t!("Fusionnée", "Merged"), Color32::from_rgb(0x8a, 0x5c, 0xd8)),
        _ => (t!("Fermée", "Closed"), err()),
    }
}

/// A tab of the pull request: its name and its count in a grey pill, underlined in the accent when
/// chosen; `alert`: the count in the accent (conversations to handle).
fn pr_tab(ui: &mut egui::Ui, label: &str, count: usize, chosen: bool, alert: bool, accent: Color32) -> egui::Response {
    let v = ui.visuals().clone();
    let font = egui::FontId::proportional(14.0);
    let small = egui::FontId::proportional(11.5);
    let text_color = if chosen { v.strong_text_color() } else { v.text_color() };
    let name = ui.fonts_mut(|f| f.layout_no_wrap(label.to_string(), font, text_color));
    let num = ui.fonts_mut(|f| f.layout_no_wrap(count.to_string(), small, if alert { text_on(accent) } else { v.text_color() }));
    let pill = egui::vec2(num.size().x + 12.0, 18.0);
    let size = egui::vec2(12.0 + name.size().x + 6.0 + pill.x + 12.0, 34.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let p = ui.painter();
    if resp.hovered() && !chosen {
        p.rect_filled(rect.shrink2(egui::vec2(0.0, 3.0)), 6.0, v.widgets.hovered.weak_bg_fill);
    }
    let y = rect.center().y;
    p.galley(egui::pos2(rect.left() + 12.0, y - name.size().y / 2.0), name.clone(), text_color);
    let pr = egui::Rect::from_min_size(egui::pos2(rect.left() + 12.0 + name.size().x + 6.0, y - pill.y / 2.0), pill);
    p.rect_filled(pr, 9.0, if alert { accent } else { icons::mix(v.panel_fill, v.text_color(), 0.12) });
    p.galley(pr.center() - num.size() / 2.0, num, v.text_color());
    if chosen {
        p.rect_filled(egui::Rect::from_min_max(egui::pos2(rect.left() + 4.0, rect.bottom() - 2.0), egui::pos2(rect.right() - 4.0, rect.bottom())), 0.0, text_color);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// The state of the pull request in a full rounded pill, as on GitHub (« Ouverte » on green).
fn state_pill(ui: &mut egui::Ui, text: &str, color: Color32) {
    let text = RichText::new(text).strong().color(text_on(color));
    ui.add(egui::Button::new(text).fill(color).corner_radius(4.0).sense(Sense::hover()).min_size(egui::vec2(0.0, 22.0)));
}

/// A branch name in monospace, on a light grey.
fn branch_pill(ui: &mut egui::Ui, name: &str) -> egui::Response {
    let bg = ui.visuals().widgets.hovered.weak_bg_fill;
    ui.add(egui::Button::new(RichText::new(name).monospace().size(12.0)).fill(bg).stroke(egui::Stroke::NONE).corner_radius(4.0))
}

fn badge(ui: &mut egui::Ui, text: &str, color: Color32) {
    let bg = icons::mix(ui.visuals().panel_fill, color, 0.18);
    ui.label(RichText::new(format!(" {text} ")).small().strong().color(color).background_color(bg));
}

/// A round avatar with the initial of `login`, in a color of its own.
fn avatar(ui: &mut egui::Ui, login: &str, size: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
    let h = login.bytes().fold(7u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32));
    let color: Color32 = egui::epaint::Hsva::new((h % 360) as f32 / 360.0, 0.45, 0.75, 1.0).into();
    ui.painter().circle_filled(rect.center(), size / 2.0, color);
    let initial: String = login.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, initial, egui::FontId::proportional(size * 0.5), Color32::WHITE);
}

/// A comment, full width: a box with a band « (avatar) bob commented 2 days ago » (or what the
/// review says) and its body.
fn comment_block(ui: &mut egui::Ui, author: &str, date: &str, tag: Option<(&str, Color32)>, body: impl FnOnce(&mut egui::Ui)) {
    ui.add_space(8.0);
    {
        let v = ui.visuals().clone();
        let edge = v.widgets.noninteractive.bg_stroke.color;
        egui::Frame::NONE.fill(v.extreme_bg_color).stroke(egui::Stroke::new(1.0_f32, edge)).corner_radius(6.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            // the band above the body (the frame is in a row: it would put them side by side)
            ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let band = egui::Frame::NONE
                .fill(v.panel_fill)
                .corner_radius(egui::CornerRadius { nw: 6, ne: 6, sw: 0, se: 0 })
                .inner_margin(egui::Margin::symmetric(12, 6))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        avatar(ui, author, 20.0);
                        ui.label(RichText::new(author).strong());
                        match tag {
                            Some((t, c)) => ui.label(RichText::new(t).color(c)),
                            None => ui.label(RichText::new(t!("a commenté", "commented")).weak()),
                        };
                        if !date.is_empty() {
                            ui.label(RichText::new(ago(date)).weak()).on_hover_text(date);
                        }
                    });
                });
            ui.painter().hline(band.response.rect.x_range(), band.response.rect.bottom(), egui::Stroke::new(1.0_f32, edge));
            egui::Frame::NONE.inner_margin(egui::Margin::symmetric(12, 10)).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.set_max_width(ui.available_width());
                body(ui)
            });
            });
        });
    }
}

/// A comment inside a conversation on code: « (avatar) bob · 2 days ago », its body under it.
fn comment_entry(ui: &mut egui::Ui, author: &str, date: &str, body: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        avatar(ui, author, 18.0);
        ui.label(RichText::new(author).strong());
        if !date.is_empty() {
            ui.label(RichText::new(ago(date)).weak()).on_hover_text(date);
        }
    });
    ui.add_space(2.0);
    body(ui);
}

/// A line of what happened (a commit pushed, a review without text): its icon, then what `add`
/// draws; what it gave.
fn event_row<R>(ui: &mut egui::Ui, icon: &str, color: Color32, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.horizontal(|ui| {
        ui.set_min_height(28.0);
        ui.add_space(6.0);
        ui.add_sized(egui::vec2(16.0, 16.0), egui::Label::new(RichText::new(icon).color(color)));
        add(ui)
    })
    .inner
}

/// A commit in the conversation, as in the Git view: its kind, its zone, what it does, its short
/// hash at the right; whether it was clicked.
fn push_row(ui: &mut egui::Ui, c: &github::Commit, author: &str, date: &str) -> bool {
    let (rect, r) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 28.0), Sense::click());
    let v = ui.visuals().clone();
    let (fg, weak, cy) = (v.text_color(), v.weak_text_color(), rect.center().y);
    if r.hovered() {
        ui.painter().rect_filled(rect, 4.0, v.widgets.hovered.weak_bg_fill.gamma_multiply(0.5));
    }
    ui.painter().circle_filled(egui::pos2(rect.left() + 18.0, cy), 3.0, weak);
    let hash = ui.painter().text(egui::pos2(rect.right() - 12.0, cy), Align2::RIGHT_CENTER, &c.oid[..c.oid.len().min(7)], egui::FontId::monospace(12.0), weak);
    let x = rect.left() + 34.0;
    let mut job = title_job(&c.message_headline, fg, weak);
    job.wrap = egui::text::TextWrapping { max_width: (hash.left() - 12.0 - x).max(40.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let g = ui.fonts_mut(|f| f.layout_job(job));
    ui.painter().galley(egui::pos2(x, (cy - g.size().y / 2.0).round()), g, fg);
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tf!("{}\n{author} · {} — clic : voir ce commit", "{}\n{author} · {} — click: show this commit", c.message_headline, ago(date)))
        .clicked()
}

/// Something that happened, on one line of the timeline: « 👁 bob reviewed 2 days ago ».
fn tracking(ui: &mut egui::Ui, icon: &str, color: Color32, author: &str, date: &str, what: &str) {
    event_row(ui, icon, color, |ui| {
        avatar(ui, author, 18.0);
        ui.label(RichText::new(author).strong());
        ui.label(RichText::new(what).weak());
        ui.label(RichText::new(ago(date)).weak()).on_hover_text(date);
    });
}

/// What happened in a pull request, for its conversation.
#[derive(Debug, PartialEq)]
enum Event {
    Opened,
    /// A general comment or a review (index in `comments`).
    Comment(usize),
    /// A conversation on lines (index in `threads`).
    Thread(usize),
    /// Commits pushed in a row by the same author the same day (indexes in `commits`).
    Push { author: String, commits: Vec<usize> },
}

/// Everything that happened, oldest first, the description at the top (as on GitHub), with its date.
fn timeline(d: &github::PrDetail, show_resolved: bool) -> Vec<(String, Event)> {
    let mut ev: Vec<(String, Event)> = vec![(d.created_at.clone(), Event::Opened)];
    ev.extend(d.comments.iter().enumerate().map(|(k, c)| (c.created_at.clone(), Event::Comment(k))));
    ev.extend(
        d.threads
            .iter()
            .enumerate()
            .filter(|(_, t)| show_resolved || !t.resolved)
            .map(|(k, t)| (t.comments.first().map_or(String::new(), |c| c.created_at.clone()), Event::Thread(k))),
    );
    for (k, c) in d.commits.iter().enumerate() {
        let author = c.author();
        match ev.last_mut() {
            Some((date, Event::Push { author: a, commits })) if *a == author && day(date) == day(&c.committed_date) => {
                commits.push(k);
                *date = c.committed_date.clone();
            }
            _ => ev.push((c.committed_date.clone(), Event::Push { author, commits: vec![k] })),
        }
    }
    // stable: things of the same second keep their order
    ev.sort_by(|a, b| (a.1 != Event::Opened).cmp(&(b.1 != Event::Opened)).then(a.0.cmp(&b.0)));
    ev
}

/// The code commented, numbered like in a diff, the commented lines highlighted.
fn code_snippet(ui: &mut egui::Ui, hunk: &str, from: usize, to: usize) {
    let rows = github::hunk_tail(hunk, (to - from + 1).max(4));
    let font = egui::FontId::monospace(12.0);
    let row_h = 18.0;
    let v = ui.visuals().clone();
    let base = v.extreme_bg_color;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), rows.len() as f32 * row_h + 6.0), Sense::hover());
    let p = ui.painter().with_clip_rect(rect);
    p.rect_filled(rect, 4.0, base);
    for (k, (old, new, kind, text)) in rows.iter().enumerate() {
        let r = egui::Rect::from_min_size(egui::pos2(rect.left(), rect.top() + 3.0 + k as f32 * row_h), egui::vec2(rect.width(), row_h));
        let commented = new.is_some_and(|n| n >= from && n <= to);
        let (tint, color) = match kind {
            '+' => (Some(icons::mix(base, ok(), 0.16)), ok()),
            '-' => (Some(icons::mix(base, err(), 0.16)), err()),
            _ => (None, v.text_color()),
        };
        if let Some(t) = tint {
            p.rect_filled(r, 0.0, t);
        }
        if commented {
            p.rect_filled(egui::Rect::from_min_size(r.min, egui::vec2(3.0, row_h)), 0.0, highlight::yellow());
        }
        let num = new.or(*old).map(|n| n.to_string()).unwrap_or_default();
        p.text(egui::pos2(r.left() + 40.0, r.center().y), Align2::RIGHT_CENTER, num, font.clone(), v.weak_text_color());
        p.text(egui::pos2(r.left() + 48.0, r.center().y), Align2::LEFT_CENTER, format!("{kind} {text}"), font.clone(), color);
    }
}

/// A conversation on lines: where, the code commented, each comment with its suggestions, then
/// the answer being written and the button to resolve it.
#[allow(clippy::too_many_arguments)]
fn thread_ui(
    ui: &mut egui::Ui,
    t: &github::Thread,
    cache: &mut egui_commonmark::CommonMarkCache,
    applied: &HashSet<String>,
    shifts: &HashMap<String, Vec<(usize, isize)>>,
    checked_out: bool,
    accent: Color32,
    in_diff: bool,
    busy: bool,
    act: &mut Option<PrAct>,
) {
    let line = t.line.or(t.original_line).unwrap_or(1);
    let start = t.start_line.unwrap_or(line);
    let v = ui.visuals().clone();
    let edge = v.widgets.noninteractive.bg_stroke.color;
    egui::Frame::NONE
        .fill(v.extreme_bg_color)
        .stroke(egui::Stroke::new(1.0_f32, edge))
        .corner_radius(6.0)
        .outer_margin(egui::Margin { left: 0, right: 0, top: 4, bottom: 4 })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            // header: the file and lines, its state
            let head = egui::Frame::NONE
                .fill(v.panel_fill)
                .corner_radius(egui::CornerRadius { nw: 6, ne: 6, sw: 0, se: 0 })
                .inner_margin(egui::Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let lines = if start < line { tf!("lignes {start}-{line}", "lines {start}-{line}") } else { tf!("ligne {line}", "line {line}") };
                        let place = if in_diff { format!("💬 {lines}") } else { format!("{} · {lines}", t.path) };
                        if ui.link(RichText::new(place).monospace().strong()).on_hover_text(t!("Ouvrir le fichier à cette ligne", "Open the file at this line")).clicked() {
                            *act = Some(PrAct::Open(t.path.clone(), line));
                        }
                        if t.resolved {
                            badge(ui, t!("résolu", "resolved"), ok());
                        }
                        if t.outdated {
                            badge(ui, t!("code modifié depuis", "code changed since"), Color32::GRAY);
                        }
                    });
                });
            ui.painter().hline(head.response.rect.x_range(), head.response.rect.bottom() - 0.5, egui::Stroke::new(1.0_f32, edge));
            egui::Frame::NONE.inner_margin(egui::Margin::symmetric(12, 10)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 4.0;
                // in the diff, the code is just above
                if let Some(first) = t.comments.first().filter(|_| !in_diff) {
                    code_snippet(ui, &first.diff_hunk, start, line);
                    ui.add_space(6.0);
                }
                for (k, c) in t.comments.iter().enumerate() {
                    if k > 0 {
                        ui.add_space(6.0);
                        ui.separator();
                        ui.add_space(4.0);
                    }
                    comment_entry(ui, &c.author, &c.created_at, |ui| {
                        for part in github::parts(&c.body) {
                            match part {
                                Part::Text(text) => {
                                    super::md::remote_viewer().show(ui, cache, &super::md::remote(&text));
                                }
                                Part::Suggestion(text) => suggestion_ui(ui, t, c, &text, start, line, applied, shifts, checked_out, accent, act),
                            }
                        }
                    });
                }
                ui.add_space(8.0);
                thread_reply(ui, t, busy, act);
            });
        });
}

/// Under a conversation: « ↩ Répondre » (a field shows only then) and « ✔ Résoudre » / « Rouvrir ».
fn thread_reply(ui: &mut egui::Ui, t: &github::Thread, busy: bool, act: &mut Option<PrAct>) {
    let key = format!("reply:{}", t.id);
    let id = draft_id(&key);
    let mut draft: Option<String> = ui.data(|d| d.get_temp(id));
    let mut close = false;
    match &mut draft {
        None => {
            ui.horizontal(|ui| {
                if ui.add_enabled(!busy, egui::Button::new(t!("↩ Répondre", "↩ Reply")).small()).clicked() {
                    draft = Some(String::new());
                    ui.data_mut(|d| d.insert_temp(id.with("focus"), true));
                }
                let (label, tip) = if t.resolved {
                    (t!("Rouvrir", "Reopen"), t!("Marquer la conversation comme non résolue", "Mark the conversation as unresolved"))
                } else {
                    (t!("✔ Résoudre", "✔ Resolve"), t!("Marquer la conversation comme résolue", "Mark the conversation as resolved"))
                };
                if ui.add_enabled(!busy, egui::Button::new(label).small()).on_hover_text(tip).clicked() {
                    *act = Some(PrAct::Resolve(t.id.clone(), !t.resolved));
                }
            });
        }
        Some(text) => {
            if let Some(body) = write_box(ui, id, text, t!("Ta réponse…   (Ctrl+Entrée envoie)", "Your reply…   (Ctrl+Enter sends)"), t!("Envoyer", "Send"), busy, &mut close) {
                *act = Some(PrAct::Reply(t.id.clone(), body));
            }
        }
    }
    ui.data_mut(|d| match draft.filter(|_| !close) {
        Some(text) => drop(d.insert_temp(id, text)),
        None => drop(d.remove_temp::<String>(id)),
    });
}

/// A field shown on demand (reply, review): Ctrl+Enter or the button sends its text (`Some`),
/// « Annuler » or Escape sets `close`. `required`: the button needs a text.
fn write_box(ui: &mut egui::Ui, id: egui::Id, text: &mut String, hint: &str, button: &str, busy: bool, close: &mut bool) -> Option<String> {
    write_box_with(ui, id, text, hint, button, busy, true, close)
}

#[allow(clippy::too_many_arguments)]
fn write_box_with(ui: &mut egui::Ui, id: egui::Id, text: &mut String, hint: &str, button: &str, busy: bool, required: bool, close: &mut bool) -> Option<String> {
    let field_id = id.with("field");
    let focused = ui.memory(|m| m.has_focus(field_id));
    // taken before the field sees it (Enter goes to the line)
    let enter = focused && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter));
    let r = ui.add(egui::TextEdit::multiline(text).id(field_id).hint_text(hint).desired_rows(3).desired_width(f32::INFINITY));
    if ui.data_mut(|d| d.remove_temp::<bool>(id.with("focus"))).is_some() {
        r.request_focus();
    }
    if r.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        *close = true;
    }
    let mut sent = None;
    ui.horizontal(|ui| {
        let can = !busy && (!required || !text.trim().is_empty());
        if ui.add_enabled(can, egui::Button::new(button)).clicked() || (enter && can) {
            sent = Some(text.trim().to_string());
        }
        if ui.button(t!("Annuler", "Cancel")).clicked() {
            *close = true;
        }
        if busy {
            super::spinner(ui);
        }
    });
    sent
}

/// My review of someone else's open pull request: « ✔ Approuver » or « ✖ Demander des
/// changements », then a field for the message (needed to ask for changes).
fn review_row(ui: &mut egui::Ui, d: &github::PrDetail, busy: bool, act: &mut Option<PrAct>) {
    if d.state != "OPEN" || d.me.is_empty() || d.me == d.author {
        return;
    }
    let key = format!("review:{}", d.number);
    let id = draft_id(&key);
    let mut draft: Option<(String, String)> = ui.data(|x| x.get_temp(id));
    let mut close = false;
    ui.add_space(8.0);
    match &mut draft {
        None => {
            ui.horizontal(|ui| {
                ui.label(RichText::new(t!("Ta revue :", "Your review:")).weak());
                let approve = ui
                    .add_enabled(!busy, egui::Button::new(RichText::new(t!("✔ Approuver", "✔ Approve")).color(ok())).small())
                    .on_hover_text(t!("Approuver la PR, avec un message si tu veux", "Approve the PR, with a message if you like"));
                let changes = ui
                    .add_enabled(!busy, egui::Button::new(RichText::new(t!("✖ Demander des changements", "✖ Request changes")).color(err())).small())
                    .on_hover_text(t!("Dire ce qui doit changer avant la fusion", "Say what must change before merging"));
                for (r, event) in [(approve, "approve"), (changes, "request-changes")] {
                    if r.clicked() {
                        draft = Some((event.to_string(), String::new()));
                        ui.data_mut(|x| x.insert_temp(id.with("focus"), true));
                    }
                }
            });
        }
        Some((event, text)) => {
            let approve = event == "approve";
            let (hint, button, label) = if approve {
                (t!("Un message (facultatif)…   (Ctrl+Entrée approuve)", "A message (optional)…   (Ctrl+Enter approves)"), t!("✔ Approuver", "✔ Approve"), t!("PR approuvée", "PR approved"))
            } else {
                (t!("Ce qui doit changer…   (Ctrl+Entrée envoie)", "What must change…   (Ctrl+Enter sends)"), t!("✖ Demander des changements", "✖ Request changes"), t!("Changements demandés", "Changes requested"))
            };
            if let Some(body) = write_box_with(ui, id, text, hint, button, busy, !approve, &mut close) {
                *act = Some(PrAct::Gh { label: label.into(), cmds: vec![github::review_args(d.number, event, &body)], draft: Some(key.clone()) });
            }
        }
    }
    ui.data_mut(|x| match draft.filter(|_| !close) {
        Some(v) => drop(x.insert_temp(id, v)),
        None => drop(x.remove_temp::<(String, String)>(id)),
    });
}

/// A suggested replacement: the lines now (red) and proposed (green), and the button to apply it.
#[allow(clippy::too_many_arguments)]
fn suggestion_ui(
    ui: &mut egui::Ui,
    t: &github::Thread,
    c: &github::LineComment,
    text: &str,
    start: usize,
    line: usize,
    applied: &HashSet<String>,
    shifts: &HashMap<String, Vec<(usize, isize)>>,
    checked_out: bool,
    accent: Color32,
    act: &mut Option<PrAct>,
) {
    let old = github::commented_lines(&c.diff_hunk, line - start + 1);
    let v = ui.visuals().clone();
    let base = v.extreme_bg_color;
    egui::Frame::NONE
        .stroke(egui::Stroke::new(1.0_f32, icons::mix(v.panel_fill, accent, 0.45)))
        .corner_radius(6.0)
        .outer_margin(egui::Margin::symmetric(0, 4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::Frame::NONE.fill(icons::mix(v.panel_fill, accent, 0.10)).inner_margin(egui::Margin::symmetric(8, 4)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(t!("Changement suggéré", "Suggested change")).small().strong().color(accent));
            });
            let font = egui::FontId::monospace(12.0);
            let new: Vec<&str> = if text.is_empty() { Vec::new() } else { text.split('\n').collect() };
            let rows: Vec<(char, &str)> = old.iter().map(|l| ('-', l.as_str())).chain(new.iter().map(|l| ('+', *l))).collect();
            let row_h = 18.0;
            let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), rows.len() as f32 * row_h + 4.0), Sense::hover());
            let p = ui.painter().with_clip_rect(rect);
            for (k, (kind, l)) in rows.iter().enumerate() {
                let r = egui::Rect::from_min_size(egui::pos2(rect.left(), rect.top() + 2.0 + k as f32 * row_h), egui::vec2(rect.width(), row_h));
                let color = if *kind == '+' { ok() } else { err() };
                p.rect_filled(r, 0.0, icons::mix(base, color, 0.16));
                p.text(egui::pos2(r.left() + 8.0, r.center().y), Align2::LEFT_CENTER, format!("{kind} {l}"), font.clone(), color);
            }
            egui::Frame::NONE.inner_margin(egui::Margin::symmetric(8, 6)).show(ui, |ui| {
                if applied.contains(&c.id) {
                    ui.label(RichText::new(t!("✔ appliquée dans ton fichier", "✔ applied in your file")).color(ok()));
                    return;
                }
                let why = if !checked_out {
                    Some(t!("Fais d'abord « ⤵ Checkout » de la PR", "First do “⤵ Checkout” of the PR"))
                } else if t.line.is_none() || t.outdated {
                    Some(t!("Le code a changé depuis ce commentaire", "The code changed since this comment"))
                } else {
                    None
                };
                let moved = shifts.get(&t.path).is_some_and(|v| v.iter().any(|(l, _)| *l >= start && *l <= line));
                ui.horizontal(|ui| {
                    let resp = ui.add_enabled(why.is_none() && !moved, filled_button(t!("Appliquer la suggestion", "Apply the suggestion"), accent));
                    if resp.on_hover_text(t!("Remplace ces lignes dans ton fichier et l'enregistre (à committer ensuite)", "Replaces these lines in your file and saves it (to commit afterwards)")).clicked() {
                        *act = Some(PrAct::Apply { id: c.id.clone(), path: t.path.clone(), start, end: line, text: text.to_string() });
                    }
                    if let Some(w) = why {
                        ui.label(RichText::new(w).small().weak());
                    }
                });
            });
        });
}

/// "2026-10-21T19:53:49Z" → "2026-10-21".
fn day(iso: &str) -> &str {
    iso.get(..10).unwrap_or(iso)
}

/// "2026-10-21T19:53:49Z" → "il y a 3 jours".
fn ago(iso: &str) -> String {
    let n = |a: usize, b: usize| iso.get(a..b).and_then(|s| s.parse::<i64>().ok());
    let (Some(y), Some(mo), Some(d)) = (n(0, 4), n(5, 7), n(8, 10)) else { return iso.to_string() };
    let (h, mi, s) = (n(11, 13).unwrap_or(0), n(14, 16).unwrap_or(0), n(17, 19).unwrap_or(0));
    // days since 1970-01-01 (civil calendar)
    let (yy, m) = if mo <= 2 { (y - 1, mo + 9) } else { (y, mo - 3) };
    let era = yy.div_euclid(400);
    let yoe = yy - era * 400;
    let doy = (153 * m + 2) / 5 + d - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    git::ago(days * 86_400 + h * 3600 + mi * 60 + s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeline_oldest_first() {
        let commit = |oid: &str, date: &str, who: &str| github::Commit {
            oid: oid.into(),
            message_headline: oid.into(),
            message_body: String::new(),
            authors: vec![github::CommitAuthor { login: who.into(), name: String::new() }],
            committed_date: date.into(),
        };
        let d = github::PrDetail {
            number: 1,
            title: String::new(),
            body: String::new(),
            author: "me".into(),
            created_at: "2026-01-01T10:00:00Z".into(),
            state: "OPEN".into(),
            is_draft: false,
            head: String::new(),
            head_oid: String::new(),
            base: String::new(),
            commits: vec![commit("a", "2026-01-01T09:00:00Z", "me"), commit("b", "2026-01-01T09:30:00Z", "me"), commit("c", "2026-01-03T09:00:00Z", "me")],
            comments: vec![github::Comment { author: github::Author { login: "bob".into() }, body: "ok".into(), created_at: "2026-01-02T08:00:00Z".into(), ..Default::default() }],
            ..Default::default()
        };
        let t: Vec<Event> = timeline(&d, false).into_iter().map(|(_, e)| e).collect();
        assert_eq!(
            t,
            vec![
                Event::Opened,
                Event::Push { author: "me".into(), commits: vec![0, 1] },
                Event::Comment(0),
                Event::Push { author: "me".into(), commits: vec![2] },
            ]
        );
    }

    #[test]
    fn iso_dates() {
        // 2026-10-21T19:53:49Z is 1792612429 seconds after 1970
        assert_eq!(ago("1970-01-01T00:00:00Z"), crate::git::ago(0));
        assert_eq!(ago("2026-10-21T19:53:49Z"), crate::git::ago(1_792_612_429));
        assert_eq!(ago("bientôt"), "bientôt");
    }
}

#[cfg(test)]
mod render_check {
    use super::*;

    fn texts(shapes: &[egui::epaint::ClippedShape]) -> String {
        let mut out = String::new();
        fn walk(s: &egui::Shape, out: &mut String) {
            match s {
                egui::Shape::Text(t) => {
                    out.push_str(t.galley.text());
                    out.push('|');
                }
                egui::Shape::Vec(v) => v.iter().for_each(|x| walk(x, out)),
                _ => {}
            }
        }
        shapes.iter().for_each(|c| walk(&c.shape, &mut out));
        out
    }

    #[test]
    fn comment_text_is_drawn() {
        let ctx = egui::Context::default();
        let mut cache = egui_commonmark::CommonMarkCache::default();
        let mut shapes = Vec::new();
        for _ in 0..3 {
            let out = crate::run_ui(&ctx, egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 800.0))), ..Default::default() }, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        comment_block(ui, "bob", "2026-01-01T00:00:00Z", None, |ui| {
                            egui_commonmark::CommonMarkViewer::new().show(ui, &mut cache, "Bonjour `_get_valid_date()` monde");
                        });
                        comment_block(ui, "alice", "2026-01-01T00:00:00Z", None, |ui| {
                            egui_commonmark::CommonMarkViewer::new().show(ui, &mut cache, "Deuxième message");
                        });
                    });
                });
            });
            shapes = out.shapes;
        }
        let t = texts(&shapes);
        assert!(t.contains("Deuxième"), "{t}");
    }

    #[test]
    fn tag_of_a_title() {
        let a = Color32::BLUE;
        assert_eq!(title_tag("[FIX] oe: hide dropped databases", a), Some(("[FIX]", err())));
        assert_eq!(title_tag("[IMP] sw: move", a), Some(("[IMP]", a)));
        assert_eq!(title_tag("[TEST] this commit", a), Some(("[TEST]", warn())));
        // not a tag: no bracket at the start, or something else in it
        assert_eq!(title_tag("fix [FIX] later", a), None);
        assert_eq!(title_tag("[#4644] x", a), None);
        assert_eq!(title_tag("[FIX", a), None);
    }

    #[test]
    fn merge_box_and_side() {
        let d = github::PrDetail {
            id: "PR_1".into(),
            number: 7,
            title: "Fix".into(),
            author: "bob".into(),
            state: "OPEN".into(),
            base: "17.0".into(),
            head: "17.0-fix".into(),
            merge_state: "BEHIND".into(),
            review_decision: "APPROVED".into(),
            reviewers: vec![("alice".into(), "APPROVED".into())],
            checks: vec![github::Check { name: "tests".into(), workflow: "CI".into(), state: github::CheckState::Fail, url: "https://github.com/o/r/actions/runs/1/job/2".into(), description: String::new() }],
            ..Default::default()
        };
        let ctx = egui::Context::default();
        let (mut method, mut delete, mut all) = (0, false, false);
        let mut shapes = Vec::new();
        for _ in 0..3 {
            let out = crate::run_ui(&ctx, egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 800.0))), ..Default::default() }, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let mut act = None;
                    merge_box(ui, &d, &mut method, &mut delete, &mut all, false, Color32::BLUE, &mut act);
                    side_info(ui, &d, &mut None);
                    comment_block(ui, "bob", "", None, |ui| {
                        ui.label("salut");
                    });
                });
            });
            shapes = out.shapes;
        }
        let t = texts(&shapes);
        for want in ["Checks", "CI / tests", "Logs", "17.0", "alice", "✔", "bob", "salut"] {
            assert!(t.contains(want), "{want}: {t}");
        }
    }

    /// Writing stays discreet: « ↩ Répondre » and « ✔ Résoudre » under a conversation, its field
    /// only after a click; « Ta revue » on someone else's open pull request, never on mine.
    #[test]
    fn reply_resolve_and_review() {
        let t = github::Thread {
            id: "PRRT_1".into(),
            path: "x.py".into(),
            line: Some(3),
            start_line: None,
            original_line: Some(3),
            side: "RIGHT".into(),
            resolved: false,
            outdated: false,
            comments: vec![github::LineComment { id: "c1".into(), author: "bob".into(), body: "pourquoi ?".into(), created_at: String::new(), diff_hunk: String::new() }],
        };
        let theirs = github::PrDetail { number: 7, author: "bob".into(), me: "alice".into(), state: "OPEN".into(), ..Default::default() };
        let mine = github::PrDetail { author: "alice".into(), ..theirs.clone() };
        let ctx = egui::Context::default();
        let draw = |d: &github::PrDetail, open_reply: bool| {
            if open_reply {
                ctx.data_mut(|x| x.insert_temp(draft_id("reply:PRRT_1"), String::from("ok, corrigé")));
            }
            let mut shapes = Vec::new();
            for _ in 0..3 {
                let out = crate::run_ui(&ctx, egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 800.0))), ..Default::default() }, |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        let mut act = None;
                        let mut cache = egui_commonmark::CommonMarkCache::default();
                        thread_ui(ui, &t, &mut cache, &HashSet::new(), &HashMap::new(), false, Color32::BLUE, false, false, &mut act);
                        review_row(ui, d, false, &mut act);
                    });
                });
                shapes = out.shapes;
            }
            texts(&shapes)
        };
        let out = draw(&theirs, false);
        for want in ["pourquoi ?", "↩ Répondre", "✔ Résoudre", "Ta revue", "✔ Approuver", "✖ Demander des changements"] {
            assert!(out.contains(want), "{want}: {out}");
        }
        assert!(!out.contains("Envoyer"), "{out}");
        assert!(!draw(&mine, false).contains("Ta revue"));
        // the reply opened: its field and its button, the buttons of the conversation gone
        let out = draw(&theirs, true);
        assert!(out.contains("ok, corrigé") && out.contains("Envoyer") && !out.contains("↩ Répondre"), "{out}");
    }

    /// The column of the reviewers, as in the view: its texts wrap inside it, none goes past its
    /// right edge (cut by the window or the panel).
    #[test]
    fn side_column_texts_stay_inside() {
        let d = github::PrDetail {
            review_decision: "REVIEW_REQUIRED".into(),
            reviewers: vec![("tfr-odoo".into(), "PENDING".into()), ("xavieralt".into(), String::new())],
            ..Default::default()
        };
        for (screen_w, side_w) in [(1000.0, 230.0), (700.0, 170.0), (1400.0, 420.0), (1000.0, 190.0)] {
        let ctx = egui::Context::default();
        let mut panel = egui::Rect::NOTHING;
        let mut shapes = Vec::new();
        for _ in 0..3 {
            let out = crate::run_ui(&ctx, egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(screen_w, 800.0))), ..Default::default() }, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let r = egui::Panel::right("pr_side").frame(crate::app::work_side(ui)).resizable(true).default_size(side_w).size_range(170.0..=420.0).show(ui, |ui| {
                        egui::ScrollArea::vertical().id_salt("pr_side_scroll").auto_shrink([false, false]).show(ui, |ui| {
                            side_info(ui, &d, &mut None);
                        });
                    });
                    panel = r.response.rect;
                });
            });
            shapes = out.shapes;
        }
        fn walk(s: &egui::Shape, out: &mut Vec<(String, egui::Rect)>) {
            match s {
                egui::Shape::Text(t) => out.push((t.galley.text().to_string(), t.galley.rect.translate(t.pos.to_vec2()))),
                egui::Shape::Vec(v) => v.iter().for_each(|x| walk(x, out)),
                _ => {}
            }
        }
        let mut texts = Vec::new();
        shapes.iter().for_each(|c| walk(&c.shape, &mut texts));
        assert!(texts.iter().any(|(t, _)| t.contains("Relecture requise")), "{texts:?}");
        for (t, r) in texts.iter().filter(|(_, r)| r.left() >= panel.left()) {
            assert!(r.right() <= panel.right() - 4.0, "{t:?} {r:?} goes past the column {panel:?}");
        }
        }
    }

    /// The whole view of a pull request, in windows of several widths: no text goes past the
    /// right edge of the window (cut there).
    #[test]
    fn pr_view_texts_stay_in_the_window() {
        let dir = std::env::temp_dir().join(format!("florm_pr_view_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("settings.toml"), "check_updates = false\nlsp = false\n").unwrap();
        let _lock = config::TEST_CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("FLORM_CONFIG", &dir);
        let commit = |oid: &str, title: &str| github::Commit { oid: oid.into(), message_headline: title.into(), message_body: String::new(), authors: Vec::new(), committed_date: String::new() };
        let d = github::PrDetail {
            number: 4644,
            title: "[FIX] account: a payment in an unrelated currency".into(),
            author: "tfr-odoo".into(),
            state: "OPEN".into(),
            base: "17.0".into(),
            head: "17.0-fix-currency-tfr".into(),
            body: "The rate was taken from an unrelated currency.".into(),
            review_decision: "REVIEW_REQUIRED".into(),
            reviewers: vec![("tfr-odoo".into(), "PENDING".into()), ("xavieralt".into(), String::new())],
            commits: vec![commit("e0487abcdef", "[FIX] account: use the currency of the payment"), commit("1234567890", "x")],
            ..Default::default()
        };
        let ctx = egui::Context::default();
        let mut app = App::with_ctx(&ctx, None);
        app.pr.detail = Some(Ok(d));
        for w in [900.0, 1280.0, 1600.0, 2400.0] {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w, 900.0));
            let mut shapes = Vec::new();
            for _ in 0..4 {
                let out = crate::run_ui(&ctx, egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
                    egui::CentralPanel::default().show(ui, |ui| app.pulls_ui(ui));
                });
                shapes = out.shapes;
            }
            fn walk(s: &egui::Shape, clip: egui::Rect, out: &mut Vec<(String, egui::Rect, egui::Rect)>) {
                match s {
                    egui::Shape::Text(t) => out.push((t.galley.text().to_string(), t.galley.rect.translate(t.pos.to_vec2()), clip)),
                    egui::Shape::Vec(v) => v.iter().for_each(|x| walk(x, clip, out)),
                    _ => {}
                }
            }
            let mut texts = Vec::new();
            shapes.iter().for_each(|c| walk(&c.shape, c.clip_rect, &mut texts));
            for (t, r, _) in &texts {
                assert!(r.right() <= w, "window {w}: {t:?} {r:?} past the window");
            }
            // the conversation stops before the column on the right, with room
            let side = texts.iter().find(|(t, ..)| t.starts_with("Relecture requise")).map(|(_, _, clip)| *clip).unwrap();
            let (_, hash, clip) = texts.iter().find(|(t, ..)| t == "e0487ab").unwrap();
            assert!(hash.right() <= side.left() - 8.0 && clip.right() <= side.left(), "window {w}: {hash:?} {clip:?} side {side:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn comments_under_their_line() {
        let diff = "diff --git a/x.py b/x.py\n--- a/x.py\n+++ b/x.py\n@@ -1,3 +1,3 @@\n a = 1\n-b = 2\n+b = 3\n c = 4";
        let lines = history::parse_diff(diff);
        let files = history::diff_files(&lines);
        let ctx = egui::Context::default();
        let mut collapsed = HashSet::new();
        let at: HashSet<usize> = [6].into();
        let mut shapes = Vec::new();
        for _ in 0..3 {
            let out = crate::run_ui(&ctx, egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 800.0))), ..Default::default() }, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let mut show = |ui: &mut egui::Ui, i: usize| {
                        ui.label(format!("NOTE sous {i}"));
                        ui.label("deuxième ligne de la note");
                    };
                    history::stacked_diff_view(ui, &lines, &files, &mut collapsed, "t", &[], &[], None, Some(history::Notes { at: &at, show: &mut show }));
                });
            });
            shapes = out.shapes;
        }
        let t = texts(&shapes);
        // the note right after "+b = 3", then the next line of code
        let (note, after) = (t.find("NOTE sous 6").expect(&t), t.find("c = 4").expect(&t));
        assert!(t.find("b = 3").unwrap() < note && note < after, "{t}");
    }
}

/// The remote of `repo` that points to the GitHub repository `full` ("owner/repo"), else origin.
fn remote_of(repo: &Path, full: &str) -> String {
    let remotes = git::stdout(repo, &["remote"]).unwrap_or_default();
    remotes
        .lines()
        .find(|r| git::stdout(repo, &["remote", "get-url", r]).ok().and_then(|u| git::parse_github(u.trim())).is_some_and(|(o, n)| format!("{o}/{n}").eq_ignore_ascii_case(full)))
        .unwrap_or("origin")
        .to_string()
}

impl App {
    /// Commit `sha` of pull request `n` in the Git view; not in the repository yet, the commits
    /// of the pull request are fetched first (in `<remote>/pr/<n>`, which the graph shows).
    pub(super) fn pr_commit_in_git(&mut self, repo: PathBuf, n: u64, sha: String) {
        if git::run(&repo, &["cat-file", "-e", &format!("{sha}^{{commit}}")]).is_ok() {
            self.git_show_commit(repo, sha);
            return;
        }
        let full = self.pr.detail.as_ref().and_then(|d| d.as_ref().ok()).and_then(|d| d.url.split("github.com/").nth(1)).map(|r| r.split("/pull/").next().unwrap_or("").to_string()).unwrap_or_default();
        let remote = remote_of(&repo, &full);
        self.set_status(tf!("git fetch {remote} : les commits de la PR #{n}…", "git fetch {remote}: the commits of PR #{n}…"));
        self.jobs.spawn(move || {
            let spec = format!("pull/{n}/head:refs/remotes/{remote}/pr/{n}");
            let r = git::run(&repo, &["fetch", &remote, &spec]);
            JobResult::PrCommitFetched(repo, sha, r)
        });
    }
}

#[cfg(test)]
mod remote_tests {
    /// The commits of a pull request are fetched from the remote of its repository.
    #[test]
    fn the_remote_of_the_repository() {
        let d = std::env::temp_dir().join(format!("florm-remote-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let g = |a: &[&str]| crate::git::run(&d, a).unwrap();
        g(&["init", "-q"]);
        g(&["remote", "add", "fork", "git@github.com:me-dev/shop.git"]);
        g(&["remote", "add", "acme", "https://github.com/acme/shop.git"]);
        assert_eq!(super::remote_of(&d, "acme/shop"), "acme");
        assert_eq!(super::remote_of(&d, "Me-Dev/shop"), "fork");
        assert_eq!(super::remote_of(&d, "x/y"), "origin");
        let _ = std::fs::remove_dir_all(&d);
    }
}

