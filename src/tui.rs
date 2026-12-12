//! `ppd`: watch the plan while the agent works, approve steps or send them back.

use crate::ops;
use crate::plan::{Evidence, Plan, Status, Store};
use anyhow::Result;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind};
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::Frame;
use std::time::{Duration, SystemTime};

enum Mode {
    Normal,
    /// Typing the note for reopening a step.
    Reopen(String),
}

struct App {
    store: Store,
    plan: Option<Plan>,
    mtime: Option<SystemTime>,
    list: ListState,
    mode: Mode,
    msg: String,
}

fn color(s: Status) -> Color {
    match s {
        Status::Pending => Color::Gray,
        Status::Active => Color::Yellow,
        Status::Done => Color::Green,
        Status::Blocked => Color::Red,
    }
}

impl App {
    fn reload(&mut self) {
        let mtime = std::fs::metadata(self.store.plan_path()).and_then(|m| m.modified()).ok();
        if mtime == self.mtime && self.plan.is_some() {
            return;
        }
        self.mtime = mtime;
        match self.store.load() {
            Ok(p) => self.plan = p,
            Err(e) => self.msg = format!("{e:#}"),
        }
        let n = self.plan.as_ref().map_or(0, |p| p.steps.len());
        if self.list.selected().is_none_or(|i| i >= n) {
            self.list.select(if n == 0 { None } else { Some(0) });
        }
    }

    fn selected_id(&self) -> Option<u32> {
        let p = self.plan.as_ref()?;
        p.steps.get(self.list.selected()?).map(|s| s.id)
    }

    fn act(&mut self, f: impl FnOnce(&Store, u32) -> Result<String>) {
        if let Some(id) = self.selected_id() {
            self.msg = match f(&self.store, id) {
                Ok(m) => m.lines().next().unwrap_or_default().to_string(),
                Err(e) => format!("{e:#}"),
            };
            self.mtime = None;
            self.reload();
        }
    }

    fn key(&mut self, code: KeyCode) -> bool {
        if let Mode::Reopen(buf) = &mut self.mode {
            match code {
                KeyCode::Esc => self.mode = Mode::Normal,
                KeyCode::Enter => {
                    let note = std::mem::take(buf);
                    self.mode = Mode::Normal;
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
        let n = self.plan.as_ref().map_or(0, |p| p.steps.len());
        match code {
            KeyCode::Char('q') | KeyCode::Esc => return false,
            KeyCode::Char('j') | KeyCode::Down if n > 0 => {
                self.list.select(Some((self.list.selected().unwrap_or(0) + 1).min(n - 1)))
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.list.select(Some(self.list.selected().unwrap_or(0).saturating_sub(1)))
            }
            KeyCode::Char('a') => self.act(|s, id| ops::approve(s, id, "approved in the TUI")),
            KeyCode::Char('x') if self.selected_id().is_some() => self.mode = Mode::Reopen(String::new()),
            KeyCode::Char('v') => {
                self.msg = "verifying…".into();
                self.act(|s, id| ops::verify(s, &[id]));
            }
            _ => {}
        }
        true
    }

    fn draw(&mut self, f: &mut Frame) {
        let [main, status] = Layout::vertical([Constraint::Min(3), Constraint::Length(1)]).areas(f.area());
        let Some(plan) = &self.plan else {
            let p = Paragraph::new(
                "No plan yet.\n\nAsk Claude to plan the work: with the ppd plugin it calls plan_create,\n\
                 or run `ppd plan \"Title\" \"Step one :: what proves it\" ...`",
            )
            .block(Block::default().borders(Borders::ALL).title(" ppd "));
            f.render_widget(p, main);
            f.render_widget(Paragraph::new(" q quit"), status);
            return;
        };
        let [left, right] = Layout::horizontal([Constraint::Percentage(40), Constraint::Percentage(60)]).areas(main);
        let items: Vec<ListItem> = plan
            .steps
            .iter()
            .map(|s| {
                ListItem::new(Line::from(vec![
                    Span::styled(format!("{} ", s.status.icon()), Style::default().fg(color(s.status))),
                    Span::raw(format!("{}. {}", s.id, s.title)),
                ]))
            })
            .collect();
        let title = format!(" {} ({}/{} done) ", plan.title, plan.count(Status::Done), plan.steps.len());
        let list = List::new(items)
            .block(Block::default().borders(Borders::ALL).title(title))
            .highlight_style(Style::default().add_modifier(Modifier::REVERSED));
        f.render_stateful_widget(list, left, &mut self.list);

        let mut lines: Vec<Line> = Vec::new();
        if let Some(s) = self.list.selected().and_then(|i| plan.steps.get(i)) {
            lines.push(Line::styled(format!("{} {}", s.status.icon(), s.title), Style::default().fg(color(s.status))));
            lines.push(Line::raw(""));
            lines.push(Line::raw(format!(
                "Done when: {}",
                if s.done_when.is_empty() { "(not set)" } else { &s.done_when }
            )));
            if let Some(r) = &s.blocked_reason {
                lines.push(Line::styled(format!("Blocked: {r}"), Style::default().fg(Color::Red)));
            }
            if let Some(r) = &s.review {
                lines.push(Line::styled(format!("Your note: {r}"), Style::default().fg(Color::Yellow)));
            }
            if let (true, Err(why)) = (s.status != Status::Done, s.check_done()) {
                lines.push(Line::styled(format!("Not provable yet: {why}"), Style::default().fg(Color::DarkGray)));
            }
            lines.push(Line::raw(""));
            lines.push(Line::styled("Proofs", Style::default().add_modifier(Modifier::BOLD)));
            if s.proofs.is_empty() {
                lines.push(Line::raw("  none"));
            }
            for p in &s.proofs {
                let mark = if p.ok {
                    Span::styled("  ✓ ", Style::default().fg(Color::Green))
                } else {
                    Span::styled("  ✗ ", Style::default().fg(Color::Red))
                };
                lines.push(Line::from(vec![
                    mark,
                    Span::raw(format!("{}: {}", p.evidence.label(), p.evidence.summary())),
                ]));
                if let Evidence::Command { output, .. } = &p.evidence {
                    for l in output.lines().rev().take(if p.ok { 3 } else { 12 }).collect::<Vec<_>>().into_iter().rev()
                    {
                        lines.push(Line::styled(format!("      {l}"), Style::default().fg(Color::DarkGray)));
                    }
                }
            }
        }
        let detail = Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .block(Block::default().borders(Borders::ALL).title(" step "));
        f.render_widget(detail, right);

        let bar = match &self.mode {
            Mode::Reopen(buf) => format!(" What is missing? {buf}▏ (Enter send back, Esc cancel)"),
            Mode::Normal if !self.msg.is_empty() => format!(" {}", self.msg),
            Mode::Normal => " j/k move  a approve  x send back with a note  v re-run proofs  q quit".into(),
        };
        f.render_widget(Paragraph::new(bar), status);
    }
}

pub fn run(store: Store) -> Result<()> {
    let mut app =
        App { store, plan: None, mtime: None, list: ListState::default(), mode: Mode::Normal, msg: String::new() };
    app.reload();
    let mut term = ratatui::init();
    let res = (|| -> Result<()> {
        loop {
            app.reload();
            term.draw(|f| app.draw(f))?;
            if event::poll(Duration::from_millis(500))? {
                if let Event::Key(k) = event::read()? {
                    if k.kind == KeyEventKind::Press {
                        if !matches!(app.mode, Mode::Reopen(_)) {
                            app.msg.clear();
                        }
                        if !app.key(k.code) {
                            return Ok(());
                        }
                    }
                }
            }
        }
    })();
    ratatui::restore();
    res
}
