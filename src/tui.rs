//! `ppd`: browse plans, follow the agent step by step, open every proof (logs, scripts, JSON,
//! YAML, CSV, images...), approve steps or send them back.

use crate::ops;
use crate::plan::{human_bytes, Evidence, Plan, Proof, Status, Store};
use crate::viewer::{self, Highlighter};
use anyhow::Result;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::Frame;
use std::time::{Duration, SystemTime};

#[derive(PartialEq)]
enum Screen {
    Plans,
    Plan,
    Viewer,
}

#[derive(PartialEq, Clone, Copy)]
enum Focus {
    Steps,
    Proofs,
}

enum Input {
    None,
    /// Typing the note for sending a step back.
    Reopen(String),
    /// Typing a search in the viewer.
    Search(String),
}

/// One selectable row of the proofs list: a proof, or one of its files.
#[derive(Clone, Copy, PartialEq)]
enum Row {
    Proof(usize),
    File(usize, usize),
}

/// An opened file, rendered for a given width.
struct Viewed {
    title: String,
    rel: String,
    info: String,
    width: u16,
    lines: Vec<Line<'static>>,
    scroll: usize,
    query: String,
}

impl Viewed {
    /// Scroll to the next (or previous) line containing the query, wrapping around; a message.
    fn find(&mut self, forward: bool) -> String {
        if self.query.is_empty() {
            return "type / to search".into();
        }
        let q = self.query.to_lowercase();
        let text = |l: &Line| l.spans.iter().map(|s| s.content.as_ref()).collect::<String>().to_lowercase();
        let hits: Vec<usize> =
            self.lines.iter().enumerate().filter(|(_, l)| text(l).contains(&q)).map(|(i, _)| i).collect();
        let next = if forward {
            hits.iter().find(|&&i| i > self.scroll).or(hits.first())
        } else {
            hits.iter().rev().find(|&&i| i < self.scroll).or(hits.last())
        };
        match next {
            Some(&i) => {
                self.scroll = i;
                let n = hits.iter().position(|&h| h == i).unwrap_or(0) + 1;
                format!("\"{}\": match {n} of {} (n next, N previous)", self.query, hits.len())
            }
            None => format!("\"{}\": no match", self.query),
        }
    }
}

struct App {
    base: Store,
    /// The plan being looked at.
    store: Store,
    plans: Vec<Plan>,
    plan: Option<Plan>,
    mtime: Option<SystemTime>,
    screen: Screen,
    focus: Focus,
    plans_list: ListState,
    steps: ListState,
    proofs: ListState,
    input: Input,
    msg: String,
    hl: Option<Highlighter>,
    viewed: Option<Viewed>,
    /// Small render of the selected file, keyed by (snapshot path, width).
    preview: Option<(String, u16, Vec<Line<'static>>)>,
    view_height: u16,
}

fn color(s: Status) -> Color {
    match s {
        Status::Pending => Color::Gray,
        Status::Active => Color::Yellow,
        Status::Done => Color::Green,
        Status::Blocked => Color::Red,
    }
}

fn dim() -> Style {
    Style::default().fg(Color::DarkGray)
}

fn rows(p: &[Proof]) -> Vec<Row> {
    let mut out = Vec::new();
    for (i, proof) in p.iter().enumerate() {
        out.push(Row::Proof(i));
        let views = proof.viewables();
        if views.len() > 1 {
            out.extend((0..views.len()).map(|j| Row::File(i, j)));
        }
    }
    out
}

fn move_sel(state: &mut ListState, n: usize, delta: isize) {
    if n == 0 {
        state.select(None);
        return;
    }
    let i = state.selected().unwrap_or(0) as isize + delta;
    state.select(Some(i.clamp(0, n as isize - 1) as usize));
}

impl App {
    fn new(base: Store) -> App {
        let mut app = App {
            store: base.clone(),
            base,
            plans: Vec::new(),
            plan: None,
            mtime: None,
            screen: Screen::Plan,
            focus: Focus::Steps,
            plans_list: ListState::default(),
            steps: ListState::default(),
            proofs: ListState::default(),
            input: Input::None,
            msg: String::new(),
            hl: None,
            viewed: None,
            preview: None,
            view_height: 20,
        };
        app.reload(true);
        if app.plan.is_none() {
            app.screen = Screen::Plans;
        }
        app
    }

    fn hl(&mut self) -> &Highlighter {
        self.hl.get_or_insert_with(Highlighter::default)
    }

    fn reload(&mut self, force: bool) {
        let mtime = self.store.plan_path().and_then(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok());
        if !force && mtime == self.mtime {
            return;
        }
        self.mtime = mtime;
        match self.store.load() {
            Ok(p) => self.plan = p,
            Err(e) => self.msg = format!("{e:#}"),
        }
        // Row 0 is step 0 (agreeing on what proves each step), then the plan's steps.
        let n = self.plan.as_ref().map_or(0, |p| p.steps.len() + 1);
        if self.steps.selected().is_none_or(|i| i >= n) {
            // Start on step 0 while it waits for the person, else on the step being worked on.
            let start = self.plan.as_ref().map(|p| {
                if p.step0_status() != Status::Done {
                    0
                } else {
                    p.steps.iter().position(|s| s.status.is_open()).map_or(1, |i| i + 1)
                }
            });
            self.steps.select(if n == 0 { None } else { start });
        }
        self.fix_proof_sel();
    }

    fn reload_plans(&mut self) {
        match self.base.list() {
            Ok(p) => self.plans = p,
            Err(e) => self.msg = format!("{e:#}"),
        }
        let n = self.plans.len();
        if self.plans_list.selected().is_none_or(|i| i >= n) {
            let cur = self.plan.as_ref().and_then(|p| self.plans.iter().position(|q| q.id == p.id));
            self.plans_list.select(if n == 0 { None } else { Some(cur.unwrap_or(0)) });
        }
    }

    fn step(&self) -> Option<&crate::plan::Step> {
        self.plan.as_ref()?.steps.get(self.steps.selected()?.checked_sub(1)?)
    }

    fn on_step0(&self) -> bool {
        self.plan.is_some() && self.steps.selected() == Some(0)
    }

    fn proof_rows(&self) -> Vec<Row> {
        self.step().map(|s| rows(&s.proofs)).unwrap_or_default()
    }

    fn fix_proof_sel(&mut self) {
        let n = self.proof_rows().len();
        if n == 0 {
            self.proofs.select(None);
        } else if self.proofs.selected().is_none_or(|i| i >= n) {
            // Newest proof first in view: select the last proof row.
            let last = self.proof_rows().iter().rposition(|r| matches!(r, Row::Proof(_))).unwrap_or(0);
            self.proofs.select(Some(last));
        }
    }

    /// The file the selected proof row points at: (title, snapshot path under .ppd/).
    fn selected_file(&self) -> Option<(String, Option<String>)> {
        let s = self.step()?;
        let row = *self.proof_rows().get(self.proofs.selected()?)?;
        let (i, j) = match row {
            Row::Proof(i) => (i, 0),
            Row::File(i, j) => (i, j),
        };
        s.proofs.get(i)?.viewables().get(j).cloned()
    }

    fn selected_id(&self) -> Option<u32> {
        if self.on_step0() {
            return Some(0);
        }
        self.step().map(|s| s.id)
    }

    fn act(&mut self, f: impl FnOnce(&Store, u32) -> Result<String>) {
        if let Some(id) = self.selected_id() {
            self.msg = match f(&self.store, id) {
                Ok(m) => m.lines().next().unwrap_or_default().to_string(),
                Err(e) => format!("{e:#}"),
            };
            self.reload(true);
        }
    }

    fn open_plan(&mut self, id: &str) {
        self.store = self.base.for_plan(id);
        self.steps.select(None);
        self.proofs.select(None);
        self.focus = Focus::Steps;
        self.reload(true);
        self.screen = Screen::Plan;
    }

    fn open_file(&mut self) {
        let Some((title, rel)) = self.selected_file() else {
            self.msg = "this proof has no file to open".into();
            return;
        };
        let Some(rel) = rel else {
            self.msg = format!("{title} was too big to keep a copy of");
            return;
        };
        self.viewed = Some(Viewed {
            title,
            rel,
            info: String::new(),
            width: 0,
            lines: Vec::new(),
            scroll: 0,
            query: String::new(),
        });
        self.screen = Screen::Viewer;
    }

    /// Render `rel` for `width`; (info line, lines).
    fn render_file(&mut self, title: &str, rel: &str, width: u16) -> (String, Vec<Line<'static>>) {
        let path = self.store.resolve(rel);
        match std::fs::read(&path) {
            Ok(bytes) => {
                // Name the kind after the original file; logs keep their .log name.
                let name = if title.starts_with("output of") { rel.to_string() } else { title.to_string() };
                let k = viewer::kind(&name, &bytes);
                let lines = viewer::render(self.hl(), &name, &bytes, width);
                let label = match (k, std::path::Path::new(&name).extension()) {
                    (viewer::Kind::Text, Some(e)) => e.to_string_lossy().to_lowercase(),
                    _ => k.label().to_string(),
                };
                (format!("{label} · {} · {}", human_bytes(bytes.len() as u64), path.display()), lines)
            }
            Err(e) => (String::new(), vec![Line::raw(format!("cannot read {}: {e}", path.display()))]),
        }
    }

    fn key(&mut self, code: KeyCode, mods: KeyModifiers) -> bool {
        if let Input::Search(buf) = &mut self.input {
            match code {
                KeyCode::Esc => self.input = Input::None,
                KeyCode::Enter => {
                    let q = std::mem::take(buf);
                    self.input = Input::None;
                    if let Some(v) = self.viewed.as_mut() {
                        v.query = q;
                        self.msg = v.find(true);
                    }
                }
                KeyCode::Backspace => {
                    buf.pop();
                }
                KeyCode::Char(c) => buf.push(c),
                _ => {}
            }
            return true;
        }
        if let Input::Reopen(buf) = &mut self.input {
            match code {
                KeyCode::Esc => self.input = Input::None,
                KeyCode::Enter => {
                    let note = std::mem::take(buf);
                    self.input = Input::None;
                    self.act(|s, id| ops::reopen(s, id, &note));
                }
                KeyCode::Backspace => {
                    buf.pop();
                }
                KeyCode::Char(c) => buf.push(c),
                _ => {}
            }
            return true;
        }
        if code == KeyCode::Char('c') && mods.contains(KeyModifiers::CONTROL) {
            return false;
        }
        match self.screen {
            Screen::Plans => match code {
                KeyCode::Char('q') => return false,
                KeyCode::Esc if self.plan.is_some() => self.screen = Screen::Plan,
                KeyCode::Char('j') | KeyCode::Down => move_sel(&mut self.plans_list, self.plans.len(), 1),
                KeyCode::Char('k') | KeyCode::Up => move_sel(&mut self.plans_list, self.plans.len(), -1),
                KeyCode::Enter | KeyCode::Char('l') | KeyCode::Right => {
                    if let Some(p) = self.plans_list.selected().and_then(|i| self.plans.get(i)) {
                        let id = p.id.clone();
                        self.open_plan(&id);
                    }
                }
                KeyCode::Char('o') => {
                    if let Some(p) = self.plans_list.selected().and_then(|i| self.plans.get(i)) {
                        let id = p.id.clone();
                        self.msg = match self.base.set_active(&id) {
                            Ok(()) => format!("\"{}\" is now the plan the agent works on", p.title),
                            Err(e) => format!("{e:#}"),
                        };
                    }
                }
                _ => {}
            },
            Screen::Plan => {
                let n_steps = self.plan.as_ref().map_or(0, |p| p.steps.len() + 1);
                let n_rows = self.proof_rows().len();
                match code {
                    KeyCode::Char('q') => return false,
                    KeyCode::Char('p') => {
                        self.reload_plans();
                        self.screen = Screen::Plans;
                    }
                    KeyCode::Esc | KeyCode::Char('h') | KeyCode::Left if self.focus == Focus::Proofs => {
                        self.focus = Focus::Steps
                    }
                    KeyCode::Esc => {
                        self.reload_plans();
                        self.screen = Screen::Plans;
                    }
                    KeyCode::Tab => {
                        self.focus = if self.focus == Focus::Steps && n_rows > 0 { Focus::Proofs } else { Focus::Steps }
                    }
                    KeyCode::Char('l') | KeyCode::Right if n_rows > 0 => self.focus = Focus::Proofs,
                    KeyCode::Enter if self.focus == Focus::Steps && n_rows > 0 => self.focus = Focus::Proofs,
                    KeyCode::Enter => self.open_file(),
                    KeyCode::Char('j') | KeyCode::Down => match self.focus {
                        Focus::Steps => {
                            move_sel(&mut self.steps, n_steps, 1);
                            self.proofs.select(None);
                            self.fix_proof_sel();
                        }
                        Focus::Proofs => move_sel(&mut self.proofs, n_rows, 1),
                    },
                    KeyCode::Char('k') | KeyCode::Up => match self.focus {
                        Focus::Steps => {
                            move_sel(&mut self.steps, n_steps, -1);
                            self.proofs.select(None);
                            self.fix_proof_sel();
                        }
                        Focus::Proofs => move_sel(&mut self.proofs, n_rows, -1),
                    },
                    KeyCode::Char('a') => self.act(|s, id| ops::approve(s, id, "approved in the TUI")),
                    KeyCode::Char('x') if self.selected_id().is_some() => self.input = Input::Reopen(String::new()),
                    KeyCode::Char('v') if !self.on_step0() => {
                        self.msg = "verifying…".into();
                        self.act(|s, id| ops::verify(s, &[id]));
                    }
                    _ => {}
                }
            }
            Screen::Viewer => {
                let page = self.view_height.max(2) as isize;
                let Some(v) = self.viewed.as_mut() else {
                    self.screen = Screen::Plan;
                    return true;
                };
                let max = v.lines.len().saturating_sub(1) as isize;
                let mut scroll = |d: isize| v.scroll = (v.scroll as isize + d).clamp(0, max) as usize;
                match code {
                    KeyCode::Char('q') | KeyCode::Esc | KeyCode::Char('h') | KeyCode::Left => {
                        self.screen = Screen::Plan
                    }
                    KeyCode::Char('/') => self.input = Input::Search(String::new()),
                    KeyCode::Char('n') => self.msg = v.find(true),
                    KeyCode::Char('N') => self.msg = v.find(false),
                    KeyCode::Char('j') | KeyCode::Down => scroll(1),
                    KeyCode::Char('k') | KeyCode::Up => scroll(-1),
                    KeyCode::Char('d') | KeyCode::PageDown | KeyCode::Char(' ') => scroll(page / 2),
                    KeyCode::Char('u') | KeyCode::PageUp => scroll(-page / 2),
                    KeyCode::Char('g') | KeyCode::Home => scroll(-max - 1),
                    KeyCode::Char('G') | KeyCode::End => scroll(max + 1),
                    KeyCode::Char('o') => {
                        let path = self.store.resolve(&v.rel);
                        let opener = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
                        self.msg = match std::process::Command::new(opener)
                            .arg(&path)
                            .stdout(std::process::Stdio::null())
                            .stderr(std::process::Stdio::null())
                            .spawn()
                        {
                            Ok(_) => format!("opened {} with {opener}", path.display()),
                            Err(e) => format!("{opener}: {e}"),
                        };
                    }
                    _ => {}
                }
            }
        }
        true
    }

    fn draw(&mut self, f: &mut Frame) {
        let [main, status] = Layout::vertical([Constraint::Min(3), Constraint::Length(1)]).areas(f.area());
        f.render_widget(ratatui::widgets::Clear, main);
        match self.screen {
            Screen::Plans => self.draw_plans(f, main),
            Screen::Plan => self.draw_plan(f, main),
            Screen::Viewer => self.draw_viewer(f, main),
        }
        let help = match self.screen {
            Screen::Plans => " j/k move  Enter open  o make active (agent works on it)  Esc back  q quit",
            Screen::Plan if self.focus == Focus::Proofs => {
                " j/k proof  Enter view  Esc steps  a approve  x send back  v re-run  p plans  q quit"
            }
            Screen::Plan if self.on_step0() => {
                " j/k step  a validate what proves each step  x send it back with a note  p plans  q quit"
            }
            Screen::Plan => {
                " j/k step  Enter/Tab proofs  a approve  x send back with a note  v re-run  p plans  q quit"
            }
            Screen::Viewer => " j/k scroll  d/u half page  g/G top/end  / search  o open outside  Esc back",
        };
        let bar = match &self.input {
            Input::Reopen(buf) => format!(" What is missing? {buf}▏ (Enter send back, Esc cancel)"),
            Input::Search(buf) => format!(" /{buf}▏ (Enter search, Esc cancel)"),
            Input::None if !self.msg.is_empty() => format!(" {}", self.msg),
            Input::None => help.to_string(),
        };
        f.render_widget(Paragraph::new(bar), status);
    }

    fn draw_plans(&mut self, f: &mut Frame, area: Rect) {
        let active = self.base.active_id();
        let items: Vec<ListItem> = self
            .plans
            .iter()
            .map(|p| {
                let done = p.count(Status::Done);
                let st = if p.is_complete() {
                    Status::Done
                } else if p.count(Status::Blocked) > 0 {
                    Status::Blocked
                } else {
                    Status::Active
                };
                ListItem::new(Line::from(vec![
                    Span::raw(if active.as_deref() == Some(&p.id) { "● " } else { "  " }),
                    Span::styled(format!("{:>3}/{:<3} ", done, p.steps.len()), Style::default().fg(color(st))),
                    Span::raw(p.title.clone()),
                    Span::styled(format!("  {}", p.id), dim()),
                ]))
            })
            .collect();
        let empty = items.is_empty();
        let list = List::new(items)
            .block(Block::default().borders(Borders::ALL).title(" plans (● the agent's active plan) "))
            .highlight_style(Style::default().add_modifier(Modifier::REVERSED));
        f.render_stateful_widget(list, area, &mut self.plans_list);
        if empty {
            let p = Paragraph::new(
                "\n  No plan yet.\n\n  Ask Claude to plan the work: with the ppd plugin it calls plan_create.\n  \
                 Or: ppd plan \"Title\" \"Step one :: what proves it :: check command\" ...",
            );
            f.render_widget(p, area.inner(ratatui::layout::Margin { horizontal: 1, vertical: 1 }));
        }
    }

    fn draw_plan(&mut self, f: &mut Frame, area: Rect) {
        let Some(plan) = self.plan.clone() else {
            self.reload_plans();
            self.screen = Screen::Plans;
            return;
        };
        let [left, right] = Layout::horizontal([Constraint::Percentage(36), Constraint::Percentage(64)]).areas(area);
        let st0 = plan.step0_status();
        let mut items: Vec<ListItem> = vec![ListItem::new(Line::from(vec![
            Span::styled(format!("{} ", st0.icon()), Style::default().fg(color(st0))),
            Span::raw(format!("0. {}", crate::plan::STEP0)),
        ]))];
        items.extend(plan.steps.iter().map(|s| {
            let mut spans = vec![
                Span::styled(format!("{} ", s.status.icon()), Style::default().fg(color(s.status))),
                Span::raw(format!("{}. {}", s.id, s.title)),
            ];
            if s.status != Status::Done && s.validated_at.is_none() {
                spans.push(Span::styled(" ?", Style::default().fg(Color::Yellow)));
            }
            ListItem::new(Line::from(spans))
        }));
        let active = self.base.active_id().as_deref() == Some(&plan.id);
        let title = format!(
            " {}{}{} ({}/{} done) ",
            if plan.tampered { "⚠ CHANGED OUTSIDE ppd, check it then run `ppd trust` · " } else { "" },
            if active { "● " } else { "" },
            plan.title,
            plan.count(Status::Done),
            plan.steps.len()
        );
        let hl = if self.focus == Focus::Steps { Modifier::REVERSED } else { Modifier::UNDERLINED };
        let list = List::new(items)
            .block(Block::default().borders(Borders::ALL).title(title))
            .highlight_style(Style::default().add_modifier(hl));
        f.render_stateful_widget(list, left, &mut self.steps);

        if self.on_step0() {
            self.draw_step0(f, right, &plan);
            return;
        }
        let Some(s) = self.step().cloned() else { return };
        let mut info: Vec<Line> = vec![Line::styled(
            format!("{} {}. {}", s.status.icon(), s.id, s.title),
            Style::default().fg(color(s.status)).add_modifier(Modifier::BOLD),
        )];
        info.push(Line::raw(format!("Done when: {}", if s.done_when.is_empty() { "(not set)" } else { &s.done_when })));
        if let Some(c) = &s.check {
            info.push(Line::raw(format!("Check: `{c}`")));
        }
        if let Some(r) = &s.blocked_reason {
            info.push(Line::styled(format!("Blocked: {r}"), Style::default().fg(Color::Red)));
        }
        if let Some(r) = s.review.as_ref().filter(|_| s.status != Status::Done) {
            info.push(Line::styled(format!("Your note: {r}"), Style::default().fg(Color::Yellow)));
        }
        if let (true, Err(why)) = (s.status != Status::Done, s.check_done()) {
            info.push(Line::styled(format!("Not provable yet: {why}"), dim()));
        }
        let inner_w = right.width.saturating_sub(2).max(1) as usize;
        let info_h = info.iter().map(|l| l.width().max(1).div_ceil(inner_w)).sum::<usize>() as u16 + 2;
        let rows = rows(&s.proofs);
        let list_h = (rows.len() as u16 + 2).clamp(3, (right.height / 3).max(3));
        let [info_a, list_a, prev_a] =
            Layout::vertical([Constraint::Length(info_h), Constraint::Length(list_h), Constraint::Min(3)]).areas(right);
        let info_block = Block::default().borders(Borders::ALL).title(" step ");
        f.render_widget(Paragraph::new(info).wrap(Wrap { trim: false }).block(info_block), info_a);

        let items: Vec<ListItem> = rows
            .iter()
            .map(|r| match *r {
                Row::Proof(i) => {
                    let p = &s.proofs[i];
                    let mark = if p.ok {
                        Span::styled("✓ ", Style::default().fg(Color::Green))
                    } else {
                        Span::styled("✗ ", Style::default().fg(Color::Red))
                    };
                    let files = p.viewables().len();
                    let more = if files > 1 { format!("  [{files} files]") } else { String::new() };
                    ListItem::new(Line::from(vec![
                        Span::styled(format!("#{} ", i + 1), dim()),
                        mark,
                        Span::styled(
                            format!("{}: ", p.evidence.label()),
                            Style::default().add_modifier(Modifier::BOLD),
                        ),
                        Span::raw(p.evidence.summary()),
                        Span::styled(more, dim()),
                    ]))
                }
                Row::File(i, j) => {
                    let title = s.proofs[i].viewables().get(j).map(|v| v.0.clone()).unwrap_or_default();
                    ListItem::new(Line::from(vec![Span::styled("     └ ", dim()), Span::raw(title)]))
                }
            })
            .collect();
        let hl = if self.focus == Focus::Proofs { Modifier::REVERSED } else { Modifier::empty() };
        let proofs = List::new(items)
            .block(Block::default().borders(Borders::ALL).title(format!(" proofs ({}) ", s.proofs.len())))
            .highlight_style(Style::default().add_modifier(hl));
        f.render_stateful_widget(proofs, list_a, &mut self.proofs);

        // Preview of the selected proof.
        let block = Block::default().borders(Borders::ALL);
        let inner = block.inner(prev_a);
        let (title, lines) = match self.selected_file() {
            Some((title, Some(rel))) => {
                let w = inner.width;
                let cached = matches!(&self.preview, Some((r, pw, _)) if *r == rel && *pw == w);
                if !cached {
                    let (_, lines) = self.render_file(&title, &rel, w);
                    self.preview = Some((rel.clone(), w, lines));
                }
                (format!(" {title} · Enter to open "), self.preview.as_ref().map(|p| p.2.clone()).unwrap_or_default())
            }
            Some((title, None)) => (format!(" {title} "), vec![Line::raw("too big to keep a copy")]),
            None => {
                let text = self
                    .proofs
                    .selected()
                    .and_then(|i| rows.get(i))
                    .and_then(|r| match r {
                        Row::Proof(i) => s.proofs.get(*i),
                        _ => None,
                    })
                    .map(|p| match &p.evidence {
                        Evidence::Commit { sha, subject, rev } => format!("commit {sha}\n{subject}\n(given as {rev})"),
                        e => e.summary(),
                    })
                    .unwrap_or_else(|| if s.proofs.is_empty() { "No proof yet.".into() } else { String::new() });
                (" preview ".into(), text.lines().map(|l| Line::raw(l.to_string())).collect())
            }
        };
        // Command output is most useful from its end.
        let skip = if title.contains("output of") { lines.len().saturating_sub(inner.height as usize) } else { 0 };
        let shown: Vec<Line> = lines.into_iter().skip(skip).collect();
        f.render_widget(Paragraph::new(shown).block(block.title(title)), prev_a);
    }

    /// Step 0: every step's definition of done, for the person to validate or send back.
    fn draw_step0(&self, f: &mut Frame, area: Rect, plan: &Plan) {
        let st = plan.step0_status();
        let mut lines = vec![
            Line::styled(
                format!("{} 0. {}", st.icon(), crate::plan::STEP0),
                Style::default().fg(color(st)).add_modifier(Modifier::BOLD),
            ),
            Line::raw(""),
        ];
        let pending = plan.unvalidated().count();
        lines.push(match (&plan.proof_review, pending) {
            (Some(r), _) => Line::styled(format!("You sent it back: {r}"), Style::default().fg(Color::Red)),
            (None, 0) => Line::styled("You validated what proves every step.", Style::default().fg(Color::Green)),
            (None, n) => Line::styled(
                format!("Claude wrote what proves each step. {n} wait for you: a validates them, x sends them back."),
                Style::default().fg(Color::Yellow),
            ),
        });
        lines.push(Line::raw(""));
        for s in &plan.steps {
            let (mark, style) = if s.status == Status::Done || s.validated_at.is_some() {
                ("✓", Style::default().fg(Color::Green))
            } else {
                ("?", Style::default().fg(Color::Yellow))
            };
            lines.push(Line::from(vec![
                Span::styled(format!("{mark} "), style),
                Span::styled(format!("{}. {}", s.id, s.title), Style::default().add_modifier(Modifier::BOLD)),
            ]));
            let dw = if s.done_when.is_empty() { "(not set)" } else { &s.done_when };
            lines.push(Line::raw(format!("    done when: {dw}")));
            match &s.check {
                Some(c) => lines.push(Line::raw(format!("    check:     `{c}`"))),
                None => lines.push(Line::styled("    check:     none (a command, file or commit will do)", dim())),
            }
        }
        let block = Block::default().borders(Borders::ALL).title(" step 0: what proves each step ");
        f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }).block(block), area);
    }

    fn draw_viewer(&mut self, f: &mut Frame, area: Rect) {
        let block = Block::default().borders(Borders::ALL);
        let inner = block.inner(area);
        self.view_height = inner.height;
        let Some(v) = self.viewed.as_ref() else { return };
        if v.width != inner.width {
            let (title, rel) = (v.title.clone(), v.rel.clone());
            let (info, lines) = self.render_file(&title, &rel, inner.width);
            let v = self.viewed.as_mut().expect("viewed");
            let first = v.width == 0;
            v.info = info;
            v.lines = lines;
            v.width = inner.width;
            if first && title.starts_with("output of") {
                v.scroll = v.lines.len().saturating_sub(inner.height as usize);
            }
        }
        let Some(v) = self.viewed.as_ref() else { return };
        let pos = format!(" {}/{} ", (v.scroll + 1).min(v.lines.len()), v.lines.len());
        let shown: Vec<Line> = v.lines.iter().skip(v.scroll).take(inner.height as usize).cloned().collect();
        let block = block
            .title(format!(" {} ", v.title))
            .title_bottom(Line::styled(format!(" {} ", v.info), dim()))
            .title_bottom(Line::from(pos).right_aligned());
        f.render_widget(Paragraph::new(shown).block(block), area);
    }
}

pub fn run(store: Store) -> Result<()> {
    let mut app = App::new(store);
    app.reload_plans();
    let mut term = ratatui::init();
    let res = (|| -> Result<()> {
        loop {
            app.reload(false);
            term.draw(|f| app.draw(f))?;
            if event::poll(Duration::from_millis(400))? {
                if let Event::Key(k) = event::read()? {
                    if k.kind == KeyEventKind::Press {
                        if matches!(app.input, Input::None) {
                            app.msg.clear();
                        }
                        if !app.key(k.code, k.modifiers) {
                            return Ok(());
                        }
                    }
                }
            } else if app.screen == Screen::Plans {
                app.reload_plans();
            }
        }
    })();
    ratatui::restore();
    res
}
