use chrono::DateTime;
use lm_core::Size;
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, BorderType, Borders, Cell, Clear, Gauge, Paragraph, Row, Table, Wrap};

use crate::order;

use super::app::{App, Category, Confirm, DlState, Download, Focus};

// Dark-canvas palette: teal primary, cyan secondary, purple accent, green
// highlight, orange link, sky blue, red error, light-gray muted. Borders are
// light brown.
const PRIMARY: Color = Color::Rgb(0, 232, 198); // teal — brand accent
const SECONDARY: Color = Color::Rgb(0, 198, 232); // cyan
const ACCENT: Color = Color::Rgb(130, 100, 255); // purple
const HIGHLIGHT: Color = Color::Rgb(100, 232, 130); // green — seeders
const LINK: Color = Color::Rgb(255, 160, 100); // orange — links
const SKY: Color = Color::Rgb(0, 210, 255); // sky blue — titles / names
const ERROR: Color = Color::Rgb(255, 100, 100); // red — leechers / errors
const MUTED: Color = Color::Rgb(200, 210, 220); // muted meta text
const TEXT: Color = Color::Rgb(0xEC, 0xEC, 0xEC); // near-white body text
const BROWN: Color = Color::Rgb(0xCB, 0xA1, 0x72); // light brown — borders
const SEL_BG: Color = Color::Rgb(0x24, 0x2C, 0x36); // selected-row background
const SEL_BG_FOCUS: Color = Color::Rgb(0x3A, 0x34, 0x5C); // selected download (focused panel)

pub fn render(f: &mut Frame, app: &mut App) {
    let has_downloads = !app.downloads.is_empty();
    let dl_height = if has_downloads { (app.downloads.len().min(6) as u16) + 2 } else { 0 };

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3), // header + search
            Constraint::Length(3), // category tabs
            Constraint::Min(5),    // results
            Constraint::Length(dl_height),
            Constraint::Length(1), // footer
        ])
        .split(f.area());

    render_header(f, app, chunks[0]);
    render_tabs(f, app, chunks[1]);
    render_results(f, app, chunks[2]);
    if has_downloads {
        render_downloads(f, app, chunks[3]);
    }
    render_footer(f, app, chunks[4]);

    if app.show_detail {
        render_detail(f, app);
    }
    if app.show_help {
        render_help(f);
    }
    if let Some(confirm) = &app.confirm {
        render_confirm(f, app, confirm);
    }
    remove_controls(f);
}

/// Names and descriptions come from strangers; escape codes in them must not
/// reach the terminal.
fn remove_controls(f: &mut Frame) {
    for cell in &mut f.buffer_mut().content {
        if cell.symbol().contains(char::is_control) {
            cell.set_symbol(" ");
        }
    }
}

/// Drops all colors. What was marked by its background is shown reversed.
pub fn remove_colors(f: &mut Frame) {
    for cell in &mut f.buffer_mut().content {
        if cell.bg != Color::Reset {
            cell.modifier.insert(Modifier::REVERSED);
        }
        cell.fg = Color::Reset;
        cell.bg = Color::Reset;
    }
}

fn render_header(f: &mut Frame, app: &App, area: Rect) {
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Length(30), Constraint::Min(20)])
        .split(area);

    let logo = Paragraph::new(Line::from(vec![
        Span::styled(" ⇅ ", Style::default().fg(PRIMARY).add_modifier(Modifier::BOLD)),
        Span::styled("LM ", Style::default().fg(TEXT).bold()),
        Span::styled("TORRENT", Style::default().fg(ACCENT).bold()),
    ]))
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(BROWN)),
    );
    f.render_widget(logo, cols[0]);

    let editing = app.focus == Focus::Search;
    let border = if editing { ACCENT } else { MUTED };
    let filtering = app.is_filtering();
    let title = if filtering { " Filter " } else { " Search " };
    let text = app.active_input();
    let selected_all = editing && app.input_selected_all && !text.is_empty();
    let query_line = if text.is_empty() && !editing {
        Span::styled(
            if filtering { "type to filter loaded results…" } else { "type to search torrents…" },
            Style::default().fg(MUTED).add_modifier(Modifier::ITALIC),
        )
    } else if selected_all {
        Span::styled(text.to_string(), Style::default().fg(Color::Black).bg(PRIMARY).bold())
    } else {
        Span::styled(text.to_string(), Style::default().fg(SKY).bold())
    };
    let search =
        Paragraph::new(Line::from(vec![Span::styled("🔍 ", Style::default().fg(PRIMARY)), query_line]))
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(border))
                    .title(Span::styled(title, Style::default().fg(border).bold())),
            );
    f.render_widget(search, cols[1]);

    if editing && !selected_all {
        // Place the cursor at its char index within the input (4 = border + "🔍 ").
        let x = cols[1].x + 4 + app.active_cursor() as u16;
        let y = cols[1].y + 1;
        f.set_cursor_position((x.min(cols[1].x + cols[1].width.saturating_sub(2)), y));
    }
}

fn render_tabs(f: &mut Frame, app: &App, area: Rect) {
    let focused = app.focus == Focus::Categories;
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(if focused { ACCENT } else { MUTED }))
        .title(Span::styled(
            " Categories ",
            Style::default().fg(if focused { ACCENT } else { PRIMARY }).bold(),
        ))
        .title_top(
            Line::from(Span::styled(
                format!(" ◆ {} ", app.source_scope()),
                Style::default().fg(LINK).bold(),
            ))
            .right_aligned(),
        );
    let inner = block.inner(area);
    f.render_widget(block, area);

    let mut spans: Vec<Span> = Vec::new();
    for (i, cat) in Category::ORDER.iter().enumerate() {
        if i > 0 {
            spans.push(Span::styled("  ", Style::default().fg(MUTED)));
        }
        let selected = *cat == app.category;
        let style = if selected {
            Style::default().fg(Color::Black).bg(PRIMARY).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(TEXT)
        };
        spans.push(Span::styled(format!(" {} ", cat.title()), style));
    }
    f.render_widget(Paragraph::new(Line::from(spans)), inner);
}

fn render_results(f: &mut Frame, app: &mut App, area: Rect) {
    let dead_note = if app.hide_dead { " · no dead" } else { "" };
    let sort_note = order::label(app.sort_by);
    let title = if app.loading {
        Span::styled(" ⟳ loading… ", Style::default().fg(LINK).bold())
    } else if app.scraping {
        Span::styled(
            format!(
                " Results ({}) · sort {sort_note}{dead_note} · ⟳ verifying SE/LE… ",
                app.results.len()
            ),
            Style::default().fg(LINK).bold(),
        )
    } else if !app.verified.is_empty() {
        Span::styled(
            format!(" Results ({}) · sort {sort_note}{dead_note} · live SE/LE ", app.results.len()),
            Style::default().fg(HIGHLIGHT).bold(),
        )
    } else {
        Span::styled(
            format!(" Results ({}) · sort {sort_note}{dead_note} ", app.results.len()),
            Style::default().fg(SKY).bold(),
        )
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(if app.focus == Focus::Results { ACCENT } else { BROWN }))
        .title(title);

    if app.results.is_empty() {
        let msg = if app.loading {
            "Fetching torrents…"
        } else {
            "No torrents to show.\n\nPress  /  to search, or  ← →  to browse a category."
        };
        let p = Paragraph::new(msg)
            .style(Style::default().fg(MUTED))
            .alignment(Alignment::Center)
            .block(block)
            .wrap(Wrap { trim: true });
        f.render_widget(p, area);
        return;
    }

    let header = Row::new(vec![
        Cell::from(""),
        Cell::from("Src"),
        Cell::from("Category"),
        Cell::from("Name"),
        Cell::from("Size"),
        Cell::from("Uploaded"),
        Cell::from("SE"),
        Cell::from("LE"),
        Cell::from("Uploader"),
    ])
    .style(Style::default().fg(ACCENT).add_modifier(Modifier::BOLD))
    .bottom_margin(1);

    let rows = app.results.iter().map(|t| {
        let (icon, label) = t.category.label();
        let marker = match app.download_for(&t.info_hash).map(|d| &d.state) {
            Some(DlState::Error(_)) => Span::styled("✗", Style::default().fg(ERROR)),
            Some(DlState::Done) => Span::styled("✓", Style::default().fg(HIGHLIGHT)),
            Some(DlState::Paused) => Span::styled("⏸", Style::default().fg(MUTED)),
            Some(_) => Span::styled("▼", Style::default().fg(PRIMARY).add_modifier(Modifier::BOLD)),
            None => Span::raw(" "),
        };
        let verified = app.is_verified(&t.info_hash);
        let (se_text, se_style) = if verified {
            let color = if t.seeders > 0 { HIGHLIGHT } else { MUTED };
            (t.seeders.to_string(), Style::default().fg(color))
        } else {
            (format!("~{}", t.seeders), Style::default().fg(MUTED))
        };
        let (le_text, le_style) = if verified {
            let color = if t.leechers > 0 { ERROR } else { MUTED };
            (t.leechers.to_string(), Style::default().fg(color))
        } else {
            (format!("~{}", t.leechers), Style::default().fg(MUTED))
        };
        let uploader_cell = match (t.uploader.as_deref(), t.status.as_deref()) {
            (Some(u), Some("vip")) => Cell::from(Line::from(vec![
                Span::styled("★ ", Style::default().fg(HIGHLIGHT).bold()),
                Span::styled(u.to_string(), Style::default().fg(ACCENT)),
            ])),
            (Some(u), Some("trusted")) => Cell::from(Line::from(vec![
                Span::styled("✓ ", Style::default().fg(HIGHLIGHT).bold()),
                Span::styled(u.to_string(), Style::default().fg(ACCENT)),
            ])),
            (Some(u), Some("remake")) => Cell::from(Line::from(vec![
                Span::styled("↺ ", Style::default().fg(LINK)),
                Span::styled(u.to_string(), Style::default().fg(ACCENT)),
            ])),
            (Some(u), _) => Cell::from(u.to_string()).style(Style::default().fg(ACCENT)),
            (None, Some("vip")) => Cell::from("★ vip").style(Style::default().fg(HIGHLIGHT).bold()),
            (None, Some("trusted")) => {
                Cell::from("✓ trusted").style(Style::default().fg(HIGHLIGHT).bold())
            }
            (None, Some("remake")) => Cell::from("↺ remake").style(Style::default().fg(LINK)),
            (None, _) => Cell::from("").style(Style::default().fg(ACCENT)),
        };
        Row::new(vec![
            Cell::from(Line::from(marker)),
            Cell::from(source_tag(&t.source)).style(Style::default().fg(LINK)),
            Cell::from(format!("{icon} {label}")).style(Style::default().fg(MUTED)),
            Cell::from(t.name.clone()).style(Style::default().fg(SKY)),
            Cell::from(Size(t.size).to_string()).style(Style::default().fg(SECONDARY)),
            Cell::from(human_date(t.added)).style(Style::default().fg(MUTED)),
            Cell::from(se_text).style(se_style),
            Cell::from(le_text).style(le_style),
            uploader_cell,
        ])
    });

    let widths = [
        Constraint::Length(1),
        Constraint::Length(5),
        Constraint::Length(10),
        Constraint::Min(20),
        Constraint::Length(10),
        Constraint::Length(10),
        Constraint::Length(7),
        Constraint::Length(7),
        Constraint::Length(14),
    ];

    let table = Table::new(rows, widths)
        .header(header)
        .block(block)
        .row_highlight_style(Style::default().bg(SEL_BG).fg(Color::White).add_modifier(Modifier::BOLD))
        .highlight_symbol(Span::styled("▶ ", Style::default().fg(PRIMARY)))
        .column_spacing(1);

    f.render_stateful_widget(table, area, &mut app.table_state);
}

fn render_downloads(f: &mut Frame, app: &App, area: Rect) {
    let focused = app.focus == Focus::Downloads;
    let resume_note = if app.persistent { "" } else { " · not saved on quit" };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(if focused { ACCENT } else { BROWN }))
        .title(Span::styled(
            format!(
                " Downloads · {} active → {}{resume_note} ",
                app.active_downloads(),
                app.output_dir.display()
            ),
            Style::default().fg(PRIMARY).bold(),
        ));
    let inner = block.inner(area);
    f.render_widget(block, area);

    let visible = inner.height as usize;
    // Scroll so the selected download stays in view.
    let offset = app.dl_selected.saturating_sub(visible.saturating_sub(1));
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints(vec![Constraint::Length(1); visible])
        .split(inner);

    for (i, (dl, row)) in app
        .downloads
        .iter()
        .enumerate()
        .skip(offset)
        .zip(rows.iter())
        .map(|((i, dl), row)| (i, (dl, row)))
    {
        let selected = focused && i == app.dl_selected;
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Length(2), Constraint::Min(10)])
            .split(*row);
        let cursor = if selected { "▶" } else { " " };
        f.render_widget(
            Paragraph::new(Span::styled(cursor, Style::default().fg(ACCENT).bold())),
            cols[0],
        );
        f.render_widget(download_gauge(dl, selected), cols[1]);
    }
}

fn download_gauge(dl: &Download, selected: bool) -> Gauge<'static> {
    let ratio =
        if dl.total > 0 { (dl.downloaded as f64 / dl.total as f64).clamp(0.0, 1.0) } else { 0.0 };
    let name = truncate(&dl.name, 34);
    let progress = format!("{} / {}", Size(dl.downloaded), Size(dl.total));
    let peers = format!("{}/{} peers", dl.peers_live, dl.peers_seen);
    let eta = dl.eta_secs.map(|s| format!(" · ETA {}", human_eta(s))).unwrap_or_default();
    let (label, color) = match &dl.state {
        DlState::Error(err) => (format!("✗ {name} — {err}"), ERROR),
        DlState::Done => (format!("✓ {name} — complete"), HIGHLIGHT),
        DlState::Paused => (format!("⏸ {name} — paused at {progress}"), MUTED),
        DlState::Queued => (format!("… {name} — fetching metadata"), SECONDARY),
        DlState::Initializing => (format!("… {name} — checking {progress} · {peers}"), SECONDARY),
        DlState::Downloading if dl.total == 0 && dl.peers_live == 0 => {
            (format!("⊘ {name} — stalled fetching metadata · {peers}"), LINK)
        }
        DlState::Downloading if dl.speed < 1.0 && dl.peers_live == 0 => {
            (format!("⊘ {name} — stalled (0 peers) · {progress}"), LINK)
        }
        DlState::Downloading => {
            (format!("▼ {name} — {progress} @ {}/s · {peers}{eta}", Size(dl.speed as u64)), PRIMARY)
        }
    };
    let is_error = matches!(dl.state, DlState::Error(_));
    Gauge::default()
        .gauge_style(Style::default().fg(color).bg(if selected { SEL_BG_FOCUS } else { SEL_BG }))
        .ratio(if is_error { 1.0 } else { ratio })
        .label(Span::styled(label, Style::default().fg(Color::White).add_modifier(Modifier::BOLD)))
}

fn render_footer(f: &mut Frame, app: &App, area: Rect) {
    let hint = |k: &'static str, d: &'static str| -> Vec<Span<'static>> {
        vec![
            Span::styled(format!(" {k} "), Style::default().fg(Color::Black).bg(PRIMARY).bold()),
            Span::styled(format!(" {d}  "), Style::default().fg(MUTED)),
        ]
    };

    let mut spans: Vec<Span> = Vec::new();
    if app.focus == Focus::Search {
        spans.extend(hint("Enter", if app.is_filtering() { "apply" } else { "search" }));
        spans.extend(hint("Tab", "focus"));
        spans.extend(hint("Esc", "results"));
        spans.extend(hint("⌫", "delete"));
    } else if app.focus == Focus::Categories {
        spans.extend(hint("←→/hl", "category"));
        spans.extend(hint("Tab", "focus"));
        spans.extend(hint("Enter/↓", "results"));
        spans.extend(hint("s", "src"));
        spans.extend(hint("/", "filter"));
        spans.extend(hint("?", "help"));
        spans.extend(hint("q", "quit"));
    } else if app.focus == Focus::Downloads {
        spans.extend(hint("↑↓/jk", "move"));
        spans.extend(hint("Tab", "focus"));
        spans.extend(hint("p", "pause/resume"));
        spans.extend(hint("x", "remove"));
        spans.extend(hint("t/Esc", "back to results"));
        spans.extend(hint("q", "quit"));
    } else {
        spans.extend(hint("Tab", "focus"));
        spans.extend(hint("s", "src"));
        spans.extend(hint("S", "sort"));
        spans.extend(hint("z", "dead"));
        spans.extend(hint("d", "dl"));
        spans.extend(hint("o", "open"));
        spans.extend(hint("w", "play"));
        spans.extend(hint("c", "copy"));
        spans.extend(hint("?", "help"));
        spans.extend(hint("q", "quit"));
    }
    f.render_widget(Paragraph::new(Line::from(spans)), area);

    let status_line =
        Line::from(vec![Span::styled(format!("{}  ", app.status), Style::default().fg(ACCENT))])
            .alignment(Alignment::Right);
    f.render_widget(Paragraph::new(status_line), area);
}

fn render_detail(f: &mut Frame, app: &App) {
    let Some(t) = app.selected() else {
        return;
    };
    let area = centered_rect((72, 74), (0, 0), f.area());
    f.render_widget(Clear, area);

    let (icon, label) = t.category.label();
    let magnet = t.magnet();

    let field = |k: &str, v: String, color: Color| -> Line<'static> {
        Line::from(vec![
            Span::styled(format!("  {k:<11}"), Style::default().fg(ACCENT).bold()),
            Span::styled(v, Style::default().fg(color)),
        ])
    };

    let verified_tag = if app.is_verified(&t.info_hash) {
        "live"
    } else if app.scraping {
        "checking…"
    } else {
        "unverified"
    };
    let mut lines = vec![
        Line::from(Span::styled(
            format!("  {}", t.name),
            Style::default().fg(SKY).add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        field("Source", t.source.clone(), LINK),
        field("Category", format!("{icon} {label}"), TEXT),
        field("Size", Size(t.size).to_string(), SECONDARY),
        field(
            "Seeders",
            format!("{} ({verified_tag})", t.seeders),
            if app.is_verified(&t.info_hash) && t.seeders > 0 { HIGHLIGHT } else { MUTED },
        ),
        field(
            "Leechers",
            format!("{} ({verified_tag})", t.leechers),
            if app.is_verified(&t.info_hash) && t.leechers > 0 { ERROR } else { MUTED },
        ),
        field("Uploaded", human_date(t.added), MUTED),
        field("Uploader", or_dash(t.uploader.clone()), ACCENT),
        field("Files", or_dash(t.num_files.map(|n| n.to_string())), MUTED),
        field("Downloads", or_dash(t.download_count.map(|n| n.to_string())), MUTED),
        field("Info hash", t.info_hash.clone(), MUTED),
        Line::from(""),
        Line::from(Span::styled("  Magnet", Style::default().fg(ACCENT).bold())),
        Line::from(Span::styled(
            format!("  {}", truncate(&magnet, area.width.saturating_sub(4) as usize)),
            Style::default().fg(LINK),
        )),
    ];

    if let Some(descr) = t.descr.as_ref().filter(|d| !d.trim().is_empty()) {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled("  Description", Style::default().fg(ACCENT).bold())));
        for l in descr.lines().take(6) {
            lines.push(Line::from(Span::styled(format!("  {l}"), Style::default().fg(Color::Gray))));
        }
    }

    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        Span::styled(" d ", Style::default().fg(Color::Black).bg(PRIMARY).bold()),
        Span::styled(" dl   ", Style::default().fg(MUTED)),
        Span::styled(" o ", Style::default().fg(Color::Black).bg(SECONDARY).bold()),
        Span::styled(" open   ", Style::default().fg(MUTED)),
        Span::styled(" w ", Style::default().fg(Color::Black).bg(ACCENT).bold()),
        Span::styled(" play   ", Style::default().fg(MUTED)),
        Span::styled(" c ", Style::default().fg(Color::Black).bg(LINK).bold()),
        Span::styled(" copy   ", Style::default().fg(MUTED)),
        Span::styled(" Esc ", Style::default().fg(Color::Black).bg(SKY).bold()),
        Span::styled(" close", Style::default().fg(MUTED)),
    ]));

    let popup = Paragraph::new(Text::from(lines)).wrap(Wrap { trim: false }).block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Double)
            .border_style(Style::default().fg(BROWN))
            .title(Span::styled(" Torrent details ", Style::default().fg(SKY).bold())),
    );
    f.render_widget(popup, area);
}

fn render_help(f: &mut Frame) {
    let area = centered_rect((56, 62), (54, 25), f.area());
    f.render_widget(Clear, area);

    let key = |k: &'static str, d: &'static str| -> Line<'static> {
        Line::from(vec![
            Span::styled(format!("   {k:<12}"), Style::default().fg(SKY).bold()),
            Span::styled(d, Style::default().fg(TEXT)),
        ])
    };

    let lines = vec![
        Line::from(""),
        key("Tab / S-Tab", "cycle focus (Search→Cat→Res→DL)"),
        key("/  or  i", "focus search / filter box"),
        key("Enter", "run search / open details"),
        key("Esc", "leave search / close popup"),
        key("↑ ↓  j k", "move selection"),
        key("PgUp PgDn", "jump by a page"),
        key("g  G", "jump to top / bottom"),
        key("← →", "previous / next category"),
        key("s", "cycle source (all / one at a time)"),
        key("S", "cycle sort (SE / Size / Date / LE)"),
        key("z", "toggle hiding dead (0 SE) torrents"),
        key("d", "download in built-in engine"),
        key("o", "open magnet in external client"),
        key("w", "stream largest file in the player"),
        key("c  or  y", "copy magnet link to clipboard"),
        key("t", "focus the downloads panel"),
        key("p  or  space", "pause / resume the selected download"),
        key("x  or  Del", "remove the selected download"),
        key("r", "refresh current view"),
        key("?", "toggle this help"),
        key("q", "quit"),
        Line::from(""),
        Line::from(Span::styled(
            "   Downloads land in the shown output folder.",
            Style::default().fg(MUTED).add_modifier(Modifier::ITALIC),
        )),
    ];

    let popup = Paragraph::new(Text::from(lines)).block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Double)
            .border_style(Style::default().fg(BROWN))
            .title(Span::styled(" Keybindings ", Style::default().fg(SKY).bold())),
    );
    f.render_widget(popup, area);
}

fn render_confirm(f: &mut Frame, app: &App, confirm: &Confirm) {
    let area = centered_rect((56, 30), (56, 6), f.area());
    f.render_widget(Clear, area);

    let key = |k: &'static str, d: &'static str| -> Line<'static> {
        Line::from(vec![
            Span::styled(format!("   {k:<6}"), Style::default().fg(SKY).bold()),
            Span::styled(d, Style::default().fg(TEXT)),
        ])
    };

    let (title, lines) = match confirm {
        Confirm::Quit => {
            let n = app.active_downloads();
            let note = if app.persistent {
                "They will resume the next time you open lm torrent."
            } else {
                "They will stop, and won't resume automatically."
            };
            (
                " Quit? ",
                vec![
                    Line::from(""),
                    Line::from(Span::styled(
                        format!("   {n} download(s) still in progress."),
                        Style::default().fg(TEXT).bold(),
                    )),
                    Line::from(Span::styled(format!("   {note}"), Style::default().fg(MUTED))),
                    Line::from(""),
                    key("y", "quit"),
                    key("n", "stay"),
                ],
            )
        }
        Confirm::Remove(hash) => {
            let name =
                app.downloads.iter().find(|d| &d.hash == hash).map(|d| d.name.as_str()).unwrap_or(hash);
            (
                " Remove download? ",
                vec![
                    Line::from(""),
                    Line::from(Span::styled(
                        format!("   {}", truncate(name, area.width.saturating_sub(6) as usize)),
                        Style::default().fg(SKY).bold(),
                    )),
                    Line::from(""),
                    key("y", "remove, keep downloaded files"),
                    key("f", "remove and delete files"),
                    key("n", "cancel"),
                ],
            )
        }
        Confirm::Overwrite(hash) => {
            let existing = app.pending.get(hash).map(|p| p.existing()).unwrap_or_default();
            let width = area.width.saturating_sub(6) as usize;
            let mut lines = vec![
                Line::from(""),
                Line::from(Span::styled(
                    format!("   {} file(s) of this torrent are already there:", existing.len()),
                    Style::default().fg(TEXT).bold(),
                )),
            ];
            // The rest of the popup needs six lines.
            for path in existing.iter().take(area.height.saturating_sub(6).max(1) as usize) {
                lines.push(Line::from(Span::styled(
                    format!("   {}", truncate(&path.display().to_string(), width)),
                    Style::default().fg(SKY),
                )));
            }
            lines.push(key("y", "keep matching parts, overwrite the rest"));
            lines.push(key("n", "cancel, change nothing"));
            (" Overwrite files? ", lines)
        }
    };

    let popup = Paragraph::new(Text::from(lines)).block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Double)
            .border_style(Style::default().fg(BROWN))
            .title(Span::styled(title, Style::default().fg(ERROR).bold())),
    );
    f.render_widget(popup, area);
}

// --- helpers ---------------------------------------------------------------

/// A popup with a share of the area, but room for `min` columns and rows of
/// content where the area has it.
fn centered_rect(percent: (u16, u16), min: (u16, u16), area: Rect) -> Rect {
    let size = |percent: u16, min: u16, full: u16| {
        let share = (u32::from(full) * u32::from(percent) / 100) as u16;
        share.max(min + 2).min(full)
    };
    let (width, height) = (size(percent.0, min.0, area.width), size(percent.1, min.1, area.height));
    Rect { x: area.x + (area.width - width) / 2, y: area.y + (area.height - height) / 2, width, height }
}

fn human_eta(secs: u64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m {}s", secs / 60, secs % 60)
    } else {
        format!("{}h {}m", secs / 3600, (secs % 3600) / 60)
    }
}

fn human_date(ts: Option<i64>) -> String {
    ts.and_then(|t| DateTime::from_timestamp(t, 0))
        .map(|d| d.format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| "—".into())
}

/// Compact label for the narrow "Src" column.
fn source_tag(id: &str) -> String {
    match id {
        "bitsearch" => "bits".into(),
        "limetorrents" => "lime".into(),
        "torrentdownload" => "tdl".into(),
        _ => id.chars().take(5).collect(),
    }
}

fn or_dash(v: Option<String>) -> String {
    v.unwrap_or_else(|| "—".into())
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let cut: String = s.chars().take(max.saturating_sub(1)).collect();
        format!("{cut}…")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn human_date_formats_unix_timestamp() {
        assert_eq!(human_date(Some(1613347200)), "2021-02-15");
        // A missing timestamp yields an em dash placeholder.
        assert_eq!(human_date(None), "—");
    }

    #[test]
    fn truncate_respects_char_boundaries() {
        assert_eq!(truncate("hello", 10), "hello");
        assert_eq!(truncate("hello world", 5), "hell…");
        // Counts characters, not bytes: multibyte input must not panic.
        assert_eq!(truncate("héllö", 10), "héllö");
    }
}
