use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Padding, Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState};
use ratatui::Frame;
use unicode_width::UnicodeWidthStr;

use crate::markdown::tag_color;
use crate::state::{AppMode, AppState};

fn shorten_path(path: &str) -> String {
    if let Some(home) = std::env::var_os("HOME") {
        let home = home.to_string_lossy();
        if let Some(rest) = path.strip_prefix(home.as_ref()) {
            return format!("~{}", rest);
        }
    }
    path.to_string()
}

pub fn draw(f: &mut Frame, state: &mut AppState) {
    draw_reader(f, state);
    match state.mode {
        AppMode::Reader | AppMode::Search => {}
        AppMode::FilePicker => draw_file_picker(f, state),
        AppMode::ThemePicker { .. } => draw_theme_picker(f, state),
        AppMode::FilterPicker { .. } => draw_filter_picker(f, state),
        AppMode::TableOfContents { .. } => draw_toc(f, state),
        AppMode::BookmarkList { .. } => draw_bookmark_list(f, state),
        AppMode::Help => draw_help(f, state),
    }
}

fn draw_tab_bar(f: &mut Frame, state: &AppState, area: Rect) {
    let theme = state.theme;
    let mut spans: Vec<Span> = Vec::new();
    spans.push(Span::styled(" ", Style::default()));

    for (i, tab) in state.tabs.iter().enumerate() {
        let name = tab
            .file_path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "[stdin]".to_string());

        if i == state.active_tab {
            spans.push(Span::styled(
                format!(" {} ", name),
                Style::default()
                    .fg(theme.selection)
                    .bg(theme.cursor_bg)
                    .add_modifier(Modifier::BOLD),
            ));
        } else {
            spans.push(Span::styled(
                format!(" {} ", name),
                Style::default().fg(theme.text_dim),
            ));
        }
        spans.push(Span::styled(" ", Style::default()));
    }

    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn draw_reader(f: &mut Frame, state: &mut AppState) {
    let area = f.area();
    let theme = state.theme;

    // Paint the theme's background over the whole screen (as cairn does), so
    // light themes don't draw their dark text on a dark terminal background.
    let outer_block = Block::default()
        .borders(Borders::ALL)
        .style(Style::default().bg(theme.background))
        .border_style(Style::default().fg(theme.border))
        .padding(Padding::horizontal(1));

    let inner = outer_block.inner(area);
    f.render_widget(outer_block, area);

    let show_tabs = state.tabs.len() > 1;

    let chunks = if show_tabs {
        Layout::vertical([
            Constraint::Length(1), // tab bar
            Constraint::Length(1), // spacer
            Constraint::Min(1),   // content
            Constraint::Length(1), // status bar
        ])
        .split(inner)
    } else {
        Layout::vertical([
            Constraint::Min(1),   // content
            Constraint::Length(1), // status bar
        ])
        .split(inner)
    };

    // Tab bar
    if show_tabs {
        draw_tab_bar(f, state, chunks[0]);
    }

    // Content area — split into gutter + body
    let full_content_area = if show_tabs { chunks[2] } else { chunks[0] };
    let status_area = if show_tabs { chunks[3] } else { chunks[1] };

    let gutter_width = 2u16;
    let content_split = Layout::horizontal([
        Constraint::Length(gutter_width),
        Constraint::Min(1),
    ])
    .split(full_content_area);
    let gutter_area = content_split[0];
    let content_area = content_split[1];

    {
        let tab = state.tab_mut();
        let _parsed = tab.get_parsed_lines(content_area.width, theme);
        let display_indices = tab.visible_line_indices();
        let total_lines = display_indices.len();
        let visible_height = content_area.height as usize;
        tab.total_lines = total_lines;
        tab.visible_height = visible_height;
    }

    let tab = state.tab();
    let display_indices = tab.visible_line_indices();
    let total_lines = display_indices.len();
    let visible_height = content_area.height as usize;
    let scroll = tab.scroll.min(total_lines.saturating_sub(visible_height));
    let cursor = tab.cursor;
    let cursor_source_line = display_indices
        .get(cursor)
        .and_then(|&idx| tab.cached_lines.get(idx).and_then(|sl| sl.source_line));

    // Build gutter lines
    let gutter_lines: Vec<Line> = display_indices[scroll..]
        .iter()
        .enumerate()
        .take(visible_height)
        .map(|(i, &line_idx)| {
            let sl = &tab.cached_lines[line_idx];
            let is_bookmarked = tab.bookmarks.contains(&(scroll + i));

            if sl.is_heading && sl.heading_text.is_some() {
                let indicator = if tab.folded_headings.contains(&line_idx) { "▶" } else { "▼" };
                return Line::from(Span::styled(
                    format!("{} ", indicator),
                    Style::default().fg(theme.text_dim),
                ));
            }
            if is_bookmarked {
                return Line::from(Span::styled(
                    "● ",
                    Style::default().fg(theme.accent),
                ));
            }
            Line::from("  ")
        })
        .collect();

    f.render_widget(Paragraph::new(gutter_lines), gutter_area);

    // Build content lines
    let visible: Vec<Line> = display_indices[scroll..]
        .iter()
        .enumerate()
        .take(visible_height)
        .map(|(i, &line_idx)| {
            let sl = &tab.cached_lines[line_idx];
            let mut line = if tab.search_query.is_empty() {
                sl.line.clone()
            } else {
                highlight_search(sl.line.clone(), &tab.search_query, theme)
            };
            // Highlight cursor line with a subtle background. For wrapped task
            // items, also highlight sibling lines that share the same source line
            // so the whole logical item is visually selected.
            let is_cursor_line = scroll + i == cursor;
            let is_wrap_companion = !is_cursor_line
                && cursor_source_line.is_some()
                && sl.source_line == cursor_source_line;
            if is_cursor_line || is_wrap_companion {
                let cursor_style = Style::default().bg(theme.cursor_bg);
                for span in &mut line.spans {
                    if span.style.bg != Some(theme.selection) {
                        span.style = span.style.bg(theme.cursor_bg);
                    }
                }
                // Pad to full width so the highlight spans the line
                let content_width: usize = line.spans.iter().map(|s| s.content.width()).sum();
                let area_width = content_area.width as usize;
                if content_width < area_width {
                    line.spans.push(Span::styled(
                        " ".repeat(area_width - content_width),
                        cursor_style,
                    ));
                }
            }
            line
        })
        .collect();

    f.render_widget(Paragraph::new(visible), content_area);

    // Scrollbar
    if state.scrollbar && total_lines > visible_height {
        let mut scrollbar_state = ScrollbarState::new(total_lines.saturating_sub(visible_height))
            .position(scroll);
        f.render_stateful_widget(
            Scrollbar::new(ScrollbarOrientation::VerticalRight)
                .thumb_style(Style::default().fg(theme.text_dim))
                .track_style(Style::default().fg(theme.border)),
            content_area,
            &mut scrollbar_state,
        );
    }

    // Status bar
    let tab = state.tab();
    let filename = tab
        .file_path
        .as_ref()
        .map(|p| shorten_path(&p.display().to_string()))
        .unwrap_or_else(|| "no file".to_string());

    let is_searching = matches!(state.mode, AppMode::Search);

    if is_searching {
        let match_info = if tab.search_matches.is_empty() {
            if tab.search_query.is_empty() {
                String::new()
            } else {
                " (no matches)".to_string()
            }
        } else {
            format!(" ({}/{})", tab.search_current + 1, tab.search_matches.len())
        };

        let status = Line::from(vec![
            Span::styled("/", Style::default().fg(theme.key)),
            Span::styled(
                tab.search_query.clone(),
                Style::default().fg(theme.text_bright),
            ),
            Span::styled(match_info, Style::default().fg(theme.text_dim)),
        ]);
        f.render_widget(Paragraph::new(status), status_area);
    } else {
        let scroll_pct = if total_lines <= visible_height {
            100
        } else {
            ((scroll as f64 / (total_lines - visible_height) as f64) * 100.0) as usize
        };

        let mut status_spans = vec![
            Span::styled(
                "mdr",
                Style::default().fg(theme.accent).add_modifier(Modifier::BOLD),
            ),
            Span::styled(" │ ", Style::default().fg(theme.border)),
            Span::styled(filename, Style::default().fg(theme.text)),
            Span::styled(" │ ", Style::default().fg(theme.border)),
            Span::styled(
                format!("{}%", scroll_pct),
                Style::default().fg(theme.text_dim),
            ),
            Span::styled(" │ ", Style::default().fg(theme.border)),
            Span::styled(
                "?:help",
                Style::default().fg(theme.key),
            ),
        ];

        if tab.filter_tasks {
            status_spans.push(Span::styled(" │ ", Style::default().fg(theme.border)));
            status_spans.push(Span::styled(
                "[tasks]",
                Style::default().fg(theme.labels.features).add_modifier(Modifier::BOLD),
            ));
        }

        if let Some(ref tag) = tab.tag_filter {
            status_spans.push(Span::styled(" │ ", Style::default().fg(theme.border)));
            status_spans.push(Span::styled(
                format!("#{}",tag),
                Style::default().fg(tag_color(tag, &theme)).add_modifier(Modifier::BOLD),
            ));
        }

        if tab.file_updated {
            status_spans.push(Span::styled(" │ ", Style::default().fg(theme.border)));
            status_spans.push(Span::styled(
                "[updated]",
                Style::default().fg(theme.labels.features).add_modifier(Modifier::BOLD),
            ));
        }

        if !tab.search_query.is_empty() {
            status_spans.push(Span::styled(" │ ", Style::default().fg(theme.border)));
            let match_info = if tab.search_matches.is_empty() {
                format!("/{}", tab.search_query)
            } else {
                format!("/{} ({}/{})", tab.search_query, tab.search_current + 1, tab.search_matches.len())
            };
            status_spans.push(Span::styled(match_info, Style::default().fg(theme.text_dim)));
        }

        f.render_widget(Paragraph::new(Line::from(status_spans)), status_area);
    }
}

/// Find case-insensitive matches of `query_lower` in `text`, returning byte
/// ranges into the original `text`. Lowercasing can change byte lengths (e.g.
/// `İ` → `i̇`), so matching is done on a lowered copy with an offset map back to
/// original character boundaries.
fn find_case_insensitive(text: &str, query_lower: &str) -> Vec<(usize, usize)> {
    if query_lower.is_empty() {
        return Vec::new();
    }
    let mut lowered = String::with_capacity(text.len());
    // For each byte of `lowered`: (start, end) of the original char it came from.
    let mut origin: Vec<(usize, usize)> = Vec::with_capacity(text.len());
    for (start, character) in text.char_indices() {
        let end = start + character.len_utf8();
        for lower in character.to_lowercase() {
            lowered.push(lower);
            origin.resize(lowered.len(), (start, end));
        }
    }

    let mut ranges: Vec<(usize, usize)> = Vec::new();
    let mut from = 0;
    while let Some(pos) = lowered[from..].find(query_lower) {
        let begin = from + pos;
        let finish = begin + query_lower.len();
        let start = origin[begin].0;
        let end = origin[finish - 1].1;
        match ranges.last_mut() {
            // Two matches inside one expanded char map to the same range.
            Some(last) if start < last.1 => last.1 = last.1.max(end),
            _ => ranges.push((start, end)),
        }
        from = finish;
    }
    ranges
}

fn highlight_search<'a>(line: Line<'a>, query: &str, theme: crate::theme::Theme) -> Line<'a> {
    let query_lower = query.to_lowercase();
    let highlight_style = Style::default()
        .fg(theme.background_dark)
        .bg(theme.selection)
        .add_modifier(Modifier::BOLD);

    let mut new_spans: Vec<Span<'a>> = Vec::new();

    for span in line.spans {
        let text = &span.content;
        let mut start = 0;
        for (match_start, match_end) in find_case_insensitive(text, &query_lower) {
            if match_start > start {
                new_spans.push(Span::styled(text[start..match_start].to_string(), span.style));
            }
            new_spans.push(Span::styled(
                text[match_start..match_end].to_string(),
                highlight_style,
            ));
            start = match_end;
        }
        if start < text.len() {
            new_spans.push(Span::styled(text[start..].to_string(), span.style));
        }
    }

    Line::from(new_spans)
}

fn centered_rect(width: u16, height: u16, area: Rect) -> Rect {
    let x = area.x + area.width.saturating_sub(width) / 2;
    let y = area.y + area.height.saturating_sub(height) / 2;
    Rect::new(x, y, width.min(area.width), height.min(area.height))
}

fn picker_rect(area: Rect) -> Rect {
    let width = if area.width > 4 {
        (area.width * 3 / 4).max(50).min(area.width - 4)
    } else {
        area.width.max(1)
    };
    let height = if area.height > 4 {
        (area.height * 3 / 4).max(6).min(area.height - 2)
    } else {
        area.height.max(1)
    };
    centered_rect(width, height, area)
}

fn draw_file_picker(f: &mut Frame, state: &AppState) {
    let theme = state.theme;
    let area = f.area();

    let popup = picker_rect(area);

    f.render_widget(Clear, area);
    f.render_widget(
        Block::default().style(Style::default().bg(theme.background_deep)),
        area,
    );
    f.render_widget(Clear, popup);

    let dir_display = shorten_path(&state.browser.current_dir.display().to_string());
    let block = Block::default()
        .borders(Borders::ALL)
        .style(Style::default().fg(theme.text).bg(theme.background))
        .border_style(Style::default().fg(theme.picker_border))
        .title(format!(" {} ", dir_display))
        .title_style(
            Style::default()
                .fg(theme.picker_accent)
                .bg(theme.background)
                .add_modifier(Modifier::BOLD),
        );

    let inner = block.inner(popup);
    f.render_widget(block, popup);

    let chunks = Layout::vertical([
        Constraint::Length(1), // filter input
        Constraint::Min(1),   // file list
        Constraint::Length(1), // hint
    ])
    .split(inner);

    // Filter input
    let filter_line = if !state.browser.filtering {
        Line::from(Span::styled(
            " press / to filter",
            Style::default()
                .fg(theme.text_dim)
                .bg(theme.background_dark),
        ))
    } else {
        Line::from(vec![
            Span::styled(
                " / ",
                Style::default()
                    .fg(theme.picker_accent)
                    .bg(theme.background_dark),
            ),
            Span::styled(
                state.browser.filter.clone(),
                Style::default()
                    .fg(theme.text)
                    .bg(theme.background_dark),
            ),
            Span::styled(
                "▏",
                Style::default()
                    .fg(theme.picker_accent)
                    .bg(theme.background_dark),
            ),
        ])
    };
    f.render_widget(
        Paragraph::new(filter_line).style(Style::default().bg(theme.background_dark)),
        chunks[0],
    );

    // File list
    let content_height = chunks[1].height as usize;
    let entries = state.browser.filtered_entries();
    let recent_heading_index = state.browser.recent_heading_index();
    let mut lines = Vec::with_capacity(content_height);
    for (index, (_, entry)) in entries
        .iter()
        .enumerate()
        .skip(state.browser.scroll_offset)
    {
        if Some(index) == recent_heading_index && lines.len() + 1 < content_height {
            lines.push(picker_recent_heading_line(
                chunks[1].width as usize,
                theme,
            ));
        }
        if lines.len() >= content_height {
            break;
        }
        lines.push(picker_entry_line(
            entry,
            &state.browser,
            index == state.browser.selected,
            chunks[1].width as usize,
            theme,
        ));
        if lines.len() >= content_height {
            break;
        }
    }
    if lines.is_empty() {
        let message = if state.browser.filter.is_empty() {
            "   No markdown files found"
        } else {
            "   No matches"
        };
        lines.push(Line::from(Span::styled(
            message,
            Style::default()
                .fg(theme.text_dim)
                .bg(theme.background),
        )));
    }
    f.render_widget(
        Paragraph::new(lines).style(Style::default().bg(theme.background)),
        chunks[1],
    );

    let status = if state.browser.recursive_loading() {
        Some((
            format!("scanning • {} shown", entries.len()),
            theme.picker_loading,
        ))
    } else {
        let position = if entries.is_empty() {
            0
        } else {
            state.browser.selected + 1
        };
        Some((format!("{position}/{}", entries.len()), theme.text_dim))
    };
    f.render_widget(
        Paragraph::new(picker_hint_line(
            if state.browser.filtering {
                &[("enter", "open"), ("esc", "clear")]
            } else {
                &[("j/k", "move"), ("enter", "open"), ("/", "filter"), ("esc", "close")]
            },
            status,
            theme,
        ))
        .style(Style::default().bg(theme.background_dark)),
        chunks[2],
    );
}

fn picker_recent_heading_line(width: usize, theme: crate::theme::Theme) -> Line<'static> {
    let label = " Most Recent ";
    let mut spans = vec![
        Span::styled("  ", Style::default().bg(theme.background)),
        Span::styled(
            label,
            Style::default()
                .fg(theme.picker_recent)
                .bg(theme.background)
                .add_modifier(Modifier::BOLD),
        ),
    ];
    let used = 2 + label.chars().count();
    if used < width {
        spans.push(Span::styled(
            "─".repeat(width - used),
            Style::default()
                .fg(theme.picker_border)
                .bg(theme.background),
        ));
    }
    Line::from(spans)
}

fn truncate_left(value: &str, max_width: usize) -> String {
    if value.width() <= max_width {
        return value.to_string();
    }
    if max_width == 0 {
        return String::new();
    }

    let suffix_width = max_width.saturating_sub(1);
    let mut suffix = Vec::new();
    let mut used = 0;
    for character in value.chars().rev() {
        let width = character.to_string().width();
        if used + width > suffix_width {
            break;
        }
        suffix.push(character);
        used += width;
    }
    suffix.reverse();
    format!("…{}", suffix.into_iter().collect::<String>())
}

fn picker_entry_line(
    entry: &crate::browser::BrowserEntry,
    browser: &crate::browser::BrowserState,
    selected: bool,
    width: usize,
    theme: crate::theme::Theme,
) -> Line<'static> {
    let background = if selected {
        theme.cursor_bg
    } else {
        theme.background
    };
    let marker_style = Style::default().fg(theme.picker_accent).bg(background);
    let icon = if entry.name == "../" {
        "↑ "
    } else if entry.is_dir {
        "› "
    } else {
        "  "
    };
    let icon_color = if entry.name == "../" {
        theme.text_dim
    } else if entry.is_dir {
        theme.picker_directory
    } else if entry.is_recent {
        theme.picker_recent
    } else {
        theme.text
    };
    let mut spans = vec![
        Span::styled(if selected { "▌ " } else { "  " }, marker_style),
        Span::styled(icon, Style::default().fg(icon_color).bg(background)),
    ];

    let matches = browser.match_indices(&entry.name);
    let basename_start = if entry.is_dir {
        0
    } else {
        entry
            .name
            .char_indices()
            .rev()
            .find(|(_, character)| *character == '/')
            .map_or(0, |(index, _)| entry.name[..=index].chars().count())
    };
    for (index, character) in entry.name.chars().enumerate() {
        let foreground = if matches.binary_search(&index).is_ok() {
            theme.picker_matched
        } else if index < basename_start || entry.name == "../" {
            theme.text_dim
        } else if entry.is_recent {
            theme.picker_recent
        } else if entry.is_dir {
            theme.picker_directory
        } else {
            theme.text
        };
        let mut style = Style::default().fg(foreground).bg(background);
        if matches.binary_search(&index).is_ok() || (selected && index >= basename_start) {
            style = style.add_modifier(Modifier::BOLD);
        }
        spans.push(Span::styled(character.to_string(), style));
    }

    let mut used: usize = spans.iter().map(|span| span.content.width()).sum();
    let recent_parent = if entry.is_recent && browser.filter.is_empty() {
        entry.path.parent()
    } else {
        None
    };
    if let Some(parent) = recent_parent {
        let parent = shorten_path(&parent.to_string_lossy());
        let available = width.saturating_sub(used + 2);
        if available >= 3 {
            let parent = truncate_left(&parent, available);
            let parent_width = parent.width();
            let gap = width.saturating_sub(used + parent_width);
            spans.push(Span::styled(
                " ".repeat(gap),
                Style::default().bg(background),
            ));
            spans.push(Span::styled(
                parent,
                Style::default().fg(theme.text_dim).bg(background),
            ));
            used = width;
        }
    }
    if used < width {
        spans.push(Span::styled(
            " ".repeat(width - used),
            Style::default().bg(background),
        ));
    }
    Line::from(spans)
}

fn picker_hint_line(
    bindings: &[(&str, &str)],
    status: Option<(String, Color)>,
    theme: crate::theme::Theme,
) -> Line<'static> {
    let mut spans = vec![Span::styled(
        " ",
        Style::default().bg(theme.background_dark),
    )];
    for (key, action) in bindings {
        spans.push(Span::styled(
            format!(" {key} "),
            Style::default()
                .fg(theme.picker_accent)
                .bg(theme.cursor_bg)
                .add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(
            format!(" {action}  "),
            Style::default()
                .fg(theme.text_dim)
                .bg(theme.background_dark),
        ));
    }
    if let Some((status, color)) = status {
        spans.push(Span::styled(
            status,
            Style::default().fg(color).bg(theme.background_dark),
        ));
    }
    Line::from(spans)
}

const THEME_HINT: &str = " ↑↓ preview  enter select  esc cancel";

/// Inner width that fits the longest theme name, the `" > "` prefix, and the hint.
fn theme_picker_content_width(state: &AppState) -> u16 {
    let longest = state
        .themes
        .iter()
        .map(|(name, _)| name.width())
        .max()
        .unwrap_or(0);
    ((longest + 3).max(THEME_HINT.width()) + 1) as u16
}

/// Popup sized to the whole catalog (not the current matches), so the box
/// keeps its size while you type.
fn theme_picker_rect(state: &AppState, area: Rect) -> Rect {
    let rows = state.themes.len().max(1) as u16;
    let height = (rows + 4).min(area.height.saturating_sub(2)).max(5);
    let width = (theme_picker_content_width(state) + 2).min(area.width.saturating_sub(4));
    centered_rect(width, height, area)
}

fn draw_theme_picker(f: &mut Frame, state: &AppState) {
    let AppMode::ThemePicker { ref filter, ref filtered, selected, .. } = state.mode else {
        return;
    };
    let theme = state.theme;
    let popup = theme_picker_rect(state, f.area());
    let dim = Style::default().fg(theme.text_dim);
    let text = Style::default().fg(theme.text);

    f.render_widget(Clear, popup);

    // Match the reader underneath, which paints `theme.background`.
    let block = Block::default()
        .borders(Borders::ALL)
        .style(Style::default().bg(theme.background))
        .border_style(Style::default().fg(theme.picker_border))
        .title(" Theme ")
        .title_style(Style::default().fg(theme.accent).add_modifier(Modifier::BOLD));

    let inner = block.inner(popup);
    f.render_widget(block, popup);

    let chunks = Layout::vertical([
        Constraint::Length(1), // filter input
        Constraint::Min(1),    // theme list
        Constraint::Length(1), // hint
    ])
    .split(inner);

    let filter_line = if filter.is_empty() {
        Line::from(Span::styled(" type to filter...", dim))
    } else {
        Line::from(vec![
            Span::styled(" > ", Style::default().fg(theme.accent)),
            Span::styled(filter.as_str(), text),
        ])
    };
    f.render_widget(Paragraph::new(filter_line), chunks[0]);

    let max_visible = usize::from(chunks[1].height).max(1);
    let scroll = selected.saturating_sub(max_visible - 1);
    let mut lines: Vec<Line> = filtered
        .iter()
        .filter_map(|&index| state.themes.get(index))
        .enumerate()
        .skip(scroll)
        .take(max_visible)
        .map(|(position, (name, _))| {
            let is_selected = position == selected;
            let prefix = if is_selected { " > " } else { "   " };
            let style = if is_selected {
                text.bg(theme.cursor_bg).add_modifier(Modifier::BOLD)
            } else {
                text
            };
            Line::from(Span::styled(format!("{prefix}{name}"), style))
        })
        .collect();
    if lines.is_empty() {
        lines.push(Line::from(Span::styled("   no matching theme", dim)));
    }
    f.render_widget(Paragraph::new(lines), chunks[1]);

    f.render_widget(Paragraph::new(Line::from(Span::styled(THEME_HINT, dim))), chunks[2]);
}

fn draw_filter_picker(f: &mut Frame, state: &AppState) {
    let (picker, filter) = match &state.mode {
        AppMode::FilterPicker { picker, filter } => (picker, filter),
        _ => return,
    };
    let theme = state.theme;
    let area = f.area();
    let options = &picker.items;

    let height = options.len() as u16 + 6; // +2 for filter input + spacer
    let width = 34;
    let popup = centered_rect(width, height, area);

    f.render_widget(Clear, popup);

    let block = Block::default()
        .borders(Borders::ALL)
        .style(Style::default().bg(theme.background))
        .border_style(Style::default().fg(theme.accent))
        .title(" Labels ")
        .title_style(Style::default().fg(theme.accent).add_modifier(Modifier::BOLD));

    let inner = block.inner(popup);
    f.render_widget(block, popup);

    let chunks = Layout::vertical([
        Constraint::Length(1), // filter input
        Constraint::Min(1),   // list
        Constraint::Length(1), // hint
    ])
    .split(inner);

    // Filter input
    let filter_line = if filter.is_empty() {
        Line::from(Span::styled(
            " type to filter...",
            Style::default().fg(theme.text_muted),
        ))
    } else {
        Line::from(vec![
            Span::styled(" > ", Style::default().fg(theme.key)),
            Span::styled(filter.clone(), Style::default().fg(theme.text_bright)),
        ])
    };
    f.render_widget(Paragraph::new(filter_line), chunks[0]);

    let lines: Vec<Line> = options
        .iter()
        .enumerate()
        .map(|(i, option)| {
            let is_selected = i == picker.selected;
            let prefix = if is_selected { " > " } else { "   " };
            let display = if option == "None" {
                "None".to_string()
            } else {
                format!("#{}", option)
            };
            let fg = if option == "None" {
                theme.text
            } else {
                crate::markdown::tag_color(option, &theme)
            };
            let style = if is_selected {
                Style::default()
                    .fg(fg)
                    .bg(theme.cursor_bg)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(fg)
            };
            let mut line = Line::from(Span::styled(format!("{}{}", prefix, display), style));
            if is_selected {
                let content_width: usize = line.spans.iter().map(|s| s.content.width()).sum();
                let area_width = chunks[1].width as usize;
                if content_width < area_width {
                    line.spans.push(Span::styled(
                        " ".repeat(area_width - content_width),
                        Style::default().bg(theme.cursor_bg),
                    ));
                }
            }
            line
        })
        .collect();

    f.render_widget(Paragraph::new(lines), chunks[1]);

    let hint = Line::from(Span::styled(
        " enter:ok  esc:cancel",
        Style::default().fg(theme.key),
    ));
    f.render_widget(Paragraph::new(hint), chunks[2]);
}

fn draw_toc(f: &mut Frame, state: &AppState) {
    let picker = match &state.mode {
        AppMode::TableOfContents { picker } => picker,
        _ => return,
    };
    let theme = state.theme;
    let area = f.area();
    let entries = &picker.items;

    let max_text_width = entries.iter()
        .map(|(text, _, level)| {
            let indent = (*level as usize).saturating_sub(1) * 2;
            indent + text.len() + 4
        })
        .max()
        .unwrap_or(20);
    let width = (max_text_width as u16 + 4).min(area.width.saturating_sub(4)).max(30);
    let height = (entries.len() as u16 + 4).min(area.height.saturating_sub(4));
    let popup = centered_rect(width, height, area);

    f.render_widget(Clear, popup);

    let block = Block::default()
        .borders(Borders::ALL)
        .style(Style::default().bg(theme.background))
        .border_style(Style::default().fg(theme.accent))
        .title(" Outline ")
        .title_style(Style::default().fg(theme.accent).add_modifier(Modifier::BOLD));

    let inner = block.inner(popup);
    f.render_widget(block, popup);

    let chunks = Layout::vertical([
        Constraint::Min(1),
        Constraint::Length(1),
    ])
    .split(inner);

    let visible_height = chunks[0].height as usize;
    let scroll = if picker.selected < picker.scroll {
        picker.selected
    } else if picker.selected >= picker.scroll + visible_height {
        picker.selected.saturating_sub(visible_height - 1)
    } else {
        picker.scroll
    };

    let lines: Vec<Line> = entries
        .iter()
        .enumerate()
        .skip(scroll)
        .take(visible_height)
        .map(|(i, (text, _, level))| {
            let is_selected = i == picker.selected;
            let indent = " ".repeat((*level as usize).saturating_sub(1) * 2);
            let prefix = if is_selected { " > " } else { "   " };
            let color = match level {
                1 => theme.heading,
                2 => theme.heading,
                _ => theme.text_bright,
            };
            let style = if is_selected {
                Style::default()
                    .fg(theme.selection)
                    .bg(theme.cursor_bg)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(color)
            };
            let mut line = Line::from(Span::styled(format!("{}{}{}", prefix, indent, text), style));
            if is_selected {
                let content_width: usize = line.spans.iter().map(|s| s.content.width()).sum();
                let area_width = chunks[0].width as usize;
                if content_width < area_width {
                    line.spans.push(Span::styled(
                        " ".repeat(area_width - content_width),
                        Style::default().bg(theme.cursor_bg),
                    ));
                }
            }
            line
        })
        .collect();

    f.render_widget(Paragraph::new(lines), chunks[0]);

    let hint = Line::from(Span::styled(
        " j/k:select  enter:jump  esc/o:cancel",
        Style::default().fg(theme.key),
    ));
    f.render_widget(Paragraph::new(hint), chunks[1]);
}

fn draw_bookmark_list(f: &mut Frame, state: &AppState) {
    let picker = match &state.mode {
        AppMode::BookmarkList { picker } => picker,
        _ => return,
    };
    let theme = state.theme;
    let area = f.area();

    let height = (picker.items.len() as u16 + 4).min(area.height.saturating_sub(4));
    let width = 56u16.min(area.width.saturating_sub(4));
    let popup = centered_rect(width, height, area);

    f.render_widget(Clear, popup);

    let block = Block::default()
        .borders(Borders::ALL)
        .style(Style::default().bg(theme.background))
        .border_style(Style::default().fg(theme.accent))
        .title(" Bookmarks ")
        .title_style(Style::default().fg(theme.accent).add_modifier(Modifier::BOLD));

    let inner = block.inner(popup);
    f.render_widget(block, popup);

    let chunks = Layout::vertical([
        Constraint::Min(1),
        Constraint::Length(1),
    ])
    .split(inner);

    let visible_height = chunks[0].height as usize;
    let scroll = if picker.selected < picker.scroll {
        picker.selected
    } else if picker.selected >= picker.scroll + visible_height {
        picker.selected.saturating_sub(visible_height - 1)
    } else {
        picker.scroll
    };

    let lines: Vec<Line> = picker.items.iter()
        .enumerate()
        .skip(scroll)
        .take(visible_height)
        .map(|(i, (_pos, text))| {
            let is_selected = i == picker.selected;
            let prefix = if is_selected { " > " } else { "   " };
            let style = if is_selected {
                Style::default()
                    .fg(theme.selection)
                    .bg(theme.cursor_bg)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.text)
            };
            let mut line = Line::from(Span::styled(format!("{}{}", prefix, text), style));
            if is_selected {
                let content_width: usize = line.spans.iter().map(|s| s.content.width()).sum();
                let area_width = chunks[0].width as usize;
                if content_width < area_width {
                    line.spans.push(Span::styled(
                        " ".repeat(area_width - content_width),
                        Style::default().bg(theme.cursor_bg),
                    ));
                }
            }
            line
        })
        .collect();

    f.render_widget(Paragraph::new(lines), chunks[0]);

    let hint = Line::from(Span::styled(
        " j/k:select  enter:jump  esc/B:cancel",
        Style::default().fg(theme.key),
    ));
    f.render_widget(Paragraph::new(hint), chunks[1]);
}

fn draw_help(f: &mut Frame, state: &AppState) {
    let theme = state.theme;
    let area = f.area();

    let help_lines = vec![
        ("j / Down",     "Move cursor down / Select next"),
        ("k / Up",       "Move cursor up / Select previous"),
        ("Ctrl-f",       "Page down"),
        ("Ctrl-b",       "Page up"),
        ("g / Home",     "Go to top"),
        ("G / End",      "Go to bottom"),
        ("Enter",        "Fold/unfold / follow link"),
        ("[ / ]",        "Fold all / unfold all"),
        ("{ / }",        "Previous / next heading"),
        ("x / Space",    "Toggle task checkbox"),
        ("Ctrl-n / p",   "Next / previous unchecked task"),
        ("u",            "Toggle unchecked task filter"),
        ("l",            "Filter by label"),
        ("o",            "Outline / table of contents"),
        ("b",            "Toggle bookmark"),
        ("B",            "Bookmark list"),
        ("' / \"",       "Next / previous bookmark"),
        ("/",            "Search"),
        ("n / N",        "Next / previous match"),
        ("f",            "File picker"),
        ("e",            "Edit in $EDITOR"),
        ("t",            "Theme picker"),
        ("Tab / S-Tab",  "Next / previous tab"),
        ("?",            "Toggle help"),
        ("q",            "Close tab / quit"),
        ("Ctrl-c",       "Quit"),
    ];

    let max_content_width = help_lines
        .iter()
        .map(|(key, desc)| format!(" {:14}{}", key, desc).len())
        .max()
        .unwrap_or(0) as u16;
    let height = help_lines.len() as u16 + 4;
    let width = (max_content_width + 4).min(area.width.saturating_sub(4)); // +4 for borders + padding
    let popup = centered_rect(width, height, area);

    f.render_widget(Clear, popup);

    let block = Block::default()
        .borders(Borders::ALL)
        .style(Style::default().bg(theme.background))
        .border_style(Style::default().fg(theme.accent))
        .title(" Help ")
        .title_style(Style::default().fg(theme.accent).add_modifier(Modifier::BOLD));

    let inner = block.inner(popup);
    f.render_widget(block, popup);

    let chunks = Layout::vertical([
        Constraint::Min(1),
        Constraint::Length(1),
    ])
    .split(inner);

    let lines: Vec<Line> = help_lines
        .iter()
        .map(|(key, desc)| {
            Line::from(vec![
                Span::styled(format!(" {:14}", key), Style::default().fg(theme.key)),
                Span::styled(*desc, Style::default().fg(theme.text)),
            ])
        })
        .collect();

    f.render_widget(Paragraph::new(lines), chunks[0]);

    let hint = Line::from(Span::styled(
        " esc/enter/?:close",
        Style::default().fg(theme.key),
    ));
    f.render_widget(Paragraph::new(hint), chunks[1]);
}

#[cfg(test)]
mod tests {
    use super::{
        draw, find_case_insensitive, highlight_search, picker_rect, theme_picker_rect, THEME_HINT,
    };
    use crate::browser::BrowserEntry;
    use crate::state::{AppMode, AppState, Tab};
    use crate::theme::default_theme;
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use ratatui::text::Line;
    use ratatui::Terminal;
    use std::path::PathBuf;

    fn find_text(buffer: &Buffer, needle: &str) -> Option<(u16, u16)> {
        let chars: Vec<String> = needle.chars().map(|ch| ch.to_string()).collect();
        for y in buffer.area.y..buffer.area.y + buffer.area.height {
            for x in buffer.area.x..buffer.area.x + buffer.area.width {
                if x + chars.len() as u16 > buffer.area.x + buffer.area.width {
                    break;
                }
                if chars
                    .iter()
                    .enumerate()
                    .all(|(offset, ch)| buffer[(x + offset as u16, y)].symbol() == ch)
                {
                    return Some((x, y));
                }
            }
        }
        None
    }

    #[test]
    fn highlight_search_handles_case_folding_that_changes_byte_length() {
        // `İ` lowercases to two chars (`i` + combining dot), shifting byte offsets.
        let line = Line::from("İstanbul is big");
        let highlighted = highlight_search(line, "i", default_theme());
        let rebuilt: String = highlighted
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();

        assert_eq!(rebuilt, "İstanbul is big");
        assert_eq!(
            find_case_insensitive("İstanbul is big", "i"),
            vec![(0, 2), (10, 11), (14, 15)]
        );
    }

    #[test]
    fn highlight_search_marks_every_ascii_match() {
        let theme = default_theme();
        let highlighted = highlight_search(Line::from("Needle and needle"), "needle", theme);
        let matched: Vec<&str> = highlighted
            .spans
            .iter()
            .filter(|span| span.style.bg == Some(theme.selection))
            .map(|span| span.content.as_ref())
            .collect();

        assert_eq!(matched, vec!["Needle", "needle"]);
    }

    #[test]
    fn reader_uses_selection_and_key_roles() {
        let theme = default_theme();
        let mut state = AppState::new_reader(
            PathBuf::from("synthetic-one.md"),
            "# Synthetic".into(),
            0,
            vec![("test".into(), theme)],
            false,
        );
        state.tabs.push(Tab::new(
            PathBuf::from("synthetic-two.md"),
            "# Synthetic".into(),
            theme,
        ));
        let mut terminal = Terminal::new(TestBackend::new(100, 32)).expect("test terminal");

        terminal
            .draw(|frame| draw(frame, &mut state))
            .expect("draw reader");
        let buffer = terminal.backend().buffer();
        let (tab_x, tab_y) = find_text(buffer, "synthetic-one.md").expect("active tab");
        assert_eq!(buffer[(tab_x, tab_y)].fg, theme.selection);

        state.mode = AppMode::Help;
        terminal
            .draw(|frame| draw(frame, &mut state))
            .expect("draw help");
        let buffer = terminal.backend().buffer();
        let (key_x, key_y) = find_text(buffer, "j / Down").expect("help key");
        assert_eq!(buffer[(key_x, key_y)].fg, theme.key);
    }

    #[test]
    fn search_match_retains_contrast_on_cursor_line() {
        let theme = default_theme();
        let mut state = AppState::new_reader(
            PathBuf::from("synthetic.md"),
            "LaTeX math".into(),
            0,
            vec![("test".into(), theme)],
            false,
        );
        state.tab_mut().search_query = "math".into();
        state.tab_mut().update_search();
        state.tab_mut().search_first();
        let mut terminal = Terminal::new(TestBackend::new(60, 10)).expect("test terminal");

        terminal
            .draw(|frame| draw(frame, &mut state))
            .expect("draw search match");
        let buffer = terminal.backend().buffer();
        let (match_x, match_y) = find_text(buffer, "math").expect("search match");
        let (line_x, line_y) = find_text(buffer, "LaTeX").expect("cursor line");

        assert_eq!(buffer[(match_x, match_y)].fg, theme.background_dark);
        assert_eq!(buffer[(match_x, match_y)].bg, theme.selection);
        assert_eq!(buffer[(line_x, line_y)].bg, theme.cursor_bg);
    }

    #[test]
    fn theme_picker_scrolls_to_selected_theme() {
        let theme = default_theme();
        let themes = (0..16)
            .map(|index| (format!("theme {index:02}"), theme))
            .collect();
        let mut state = AppState::new_reader(
            PathBuf::from("synthetic.md"),
            "# Synthetic".into(),
            15,
            themes,
            false,
        );
        state.open_theme_picker();
        let mut terminal = Terminal::new(TestBackend::new(60, 10)).expect("test terminal");

        terminal
            .draw(|frame| draw(frame, &mut state))
            .expect("draw theme picker");

        assert!(find_text(terminal.backend().buffer(), "theme 15").is_some());
    }

    #[test]
    fn theme_picker_fits_content_and_matches_cairn_layout() {
        let theme = default_theme();
        let names = ["fire", "catppuccin macchiato", "tokyo night moon"];
        let mut state = AppState::new_reader(
            PathBuf::from("synthetic.md"),
            "# Synthetic".into(),
            2,
            names.iter().map(|name| (name.to_string(), theme)).collect(),
            false,
        );
        state.open_theme_picker();
        let area = Rect::new(0, 0, 100, 40);
        let popup = theme_picker_rect(&state, area);
        let mut terminal =
            Terminal::new(TestBackend::new(area.width, area.height)).expect("test terminal");

        terminal
            .draw(|frame| draw(frame, &mut state))
            .expect("draw theme picker");
        let buffer = terminal.backend().buffer();

        // Width comes from the hint line (longer than any name); height is
        // three names plus filter, hint, and two borders.
        assert_eq!(popup.width, unicode_width::UnicodeWidthStr::width(THEME_HINT) as u16 + 3);
        assert_eq!(popup.height, 7);
        assert_eq!(buffer[(popup.x, popup.y)].fg, theme.picker_border);
        let (title_x, title_y) = find_text(buffer, "Theme").expect("title");
        assert_eq!(buffer[(title_x, title_y)].fg, theme.accent);
        let (prompt_x, prompt_y) = find_text(buffer, "type to filter...").expect("filter prompt");
        assert_eq!(buffer[(prompt_x, prompt_y)].fg, theme.text_dim);
        assert!(find_text(buffer, "↑↓ preview  enter select  esc cancel").is_some());
        // The current theme is highlighted with a marker; others are not.
        let (marker_x, marker_y) = find_text(buffer, "> tokyo night moon").expect("selected row");
        assert_eq!(buffer[(marker_x, marker_y)].bg, theme.cursor_bg);
        assert!(find_text(buffer, "> fire").is_none());
    }

    #[test]
    fn light_theme_paints_background_everywhere() {
        let light = crate::theme::Theme {
            background: ratatui::style::Color::Rgb(225, 226, 231),
            ..default_theme()
        };
        let mut state = AppState::new_reader(
            PathBuf::from("synthetic.md"),
            "# Synthetic".into(),
            0,
            vec![("tokyo night day".into(), light)],
            false,
        );
        state.open_theme_picker();
        let area = Rect::new(0, 0, 80, 20);
        let popup = theme_picker_rect(&state, area);
        let mut terminal =
            Terminal::new(TestBackend::new(area.width, area.height)).expect("test terminal");

        terminal
            .draw(|frame| draw(frame, &mut state))
            .expect("draw theme picker");
        let buffer = terminal.backend().buffer();

        // No cell, reader or popup, falls through to the terminal's own
        // background, so a light theme is never drawn on a dark terminal.
        for y in area.top()..area.bottom() {
            for x in area.left()..area.right() {
                assert_ne!(buffer[(x, y)].bg, ratatui::style::Color::Reset, "cell ({x}, {y})");
            }
        }
        let inside = (popup.x + popup.width - 2, popup.y + 2);
        assert_eq!(buffer[inside].bg, light.background);
    }

    #[test]
    fn theme_picker_filters_by_every_word_and_previews_match() {
        let base = default_theme();
        let moon = crate::theme::Theme { background: ratatui::style::Color::Rgb(1, 2, 3), ..base };
        let mut state = AppState::new_reader(
            PathBuf::from("synthetic.md"),
            "# Synthetic".into(),
            0,
            vec![
                ("fire".into(), base),
                ("tokyo night".into(), base),
                ("tokyo night moon".into(), moon),
            ],
            false,
        );
        state.open_theme_picker();
        for c in "night moon".chars() {
            state.theme_picker_push(c);
        }

        let AppMode::ThemePicker { ref filtered, .. } = state.mode else {
            panic!("theme picker should stay open");
        };
        assert_eq!(filtered, &vec![2]);
        assert_eq!(state.theme, moon, "highlighted match is previewed");

        // No match: fall back to the original theme and show a message.
        state.theme_picker_push('z');
        assert_eq!(state.theme_index, 0);
        let mut terminal = Terminal::new(TestBackend::new(60, 20)).expect("test terminal");
        terminal
            .draw(|frame| draw(frame, &mut state))
            .expect("draw theme picker");
        assert!(find_text(terminal.backend().buffer(), "no matching theme").is_some());

        // Esc restores the original theme.
        state.theme_picker_cancel();
        assert_eq!(state.theme, base);
        assert!(matches!(state.mode, AppMode::Reader));
    }

    #[test]
    fn theme_picker_reselects_original_when_filter_cleared() {
        let theme = default_theme();
        let mut state = AppState::new_reader(
            PathBuf::from("synthetic.md"),
            "# Synthetic".into(),
            1,
            vec![("alpha".into(), theme), ("beta".into(), theme), ("gamma".into(), theme)],
            false,
        );
        state.open_theme_picker();
        state.theme_picker_push('a');
        state.theme_picker_pop();

        let AppMode::ThemePicker { selected, .. } = state.mode else {
            panic!("theme picker should stay open");
        };
        assert_eq!(selected, 1);
        assert_eq!(state.theme_index, 1);
    }

    #[test]
    fn file_picker_uses_layered_theme_and_selection_marker() {
        let theme = default_theme();
        let mut state = AppState::new_picker(
            PathBuf::from("synthetic"),
            0,
            vec![("test".into(), theme)],
            false,
        );
        state.browser.entries = vec![BrowserEntry {
            name: "notes.md".into(),
            path: PathBuf::from("notes.md"),
            is_dir: false,
            is_recent: false,
        }];
        state.browser.filtered_indices = vec![0];
        let area = Rect::new(0, 0, 80, 30);
        let popup = picker_rect(area);
        let mut terminal =
            Terminal::new(TestBackend::new(area.width, area.height)).expect("test terminal");

        terminal
            .draw(|frame| draw(frame, &mut state))
            .expect("draw picker");
        let buffer = terminal.backend().buffer();

        assert_eq!(buffer[(0, 0)].symbol(), " ");
        assert_eq!(buffer[(0, 0)].bg, theme.background_deep);
        assert_eq!(buffer[(popup.x, popup.y)].fg, theme.picker_border);
        assert_eq!(buffer[(popup.x + 1, popup.y + 1)].bg, theme.background_dark);
        assert_eq!(buffer[(popup.x + 1, popup.y + 2)].symbol(), "▌");
        assert_eq!(buffer[(popup.x + 1, popup.y + 2)].bg, theme.cursor_bg);
    }

    #[test]
    fn file_picker_labels_recent_documents_with_parent_directory() {
        let theme = default_theme();
        let mut state = AppState::new_picker(
            PathBuf::from("synthetic"),
            0,
            vec![("test".into(), theme)],
            false,
        );
        state.browser.entries = vec![BrowserEntry {
            name: "recent.md".into(),
            path: PathBuf::from("/synthetic/project/recent.md"),
            is_dir: false,
            is_recent: true,
        }];
        state.browser.filtered_indices = vec![0];
        let area = Rect::new(0, 0, 80, 30);
        let popup = picker_rect(area);
        let mut terminal =
            Terminal::new(TestBackend::new(area.width, area.height)).expect("test terminal");

        terminal
            .draw(|frame| draw(frame, &mut state))
            .expect("draw picker");
        let buffer = terminal.backend().buffer();
        let rendered: String = (popup.y + 1..popup.y + popup.height - 1)
            .flat_map(|y| {
                (popup.x + 1..popup.x + popup.width - 1)
                    .map(move |x| buffer[(x, y)].symbol().to_string())
            })
            .collect();

        assert!(rendered.contains("Most Recent"));
        assert!(rendered.contains("/synthetic/project"));
        let (path_x, path_y) = find_text(buffer, "/synthetic/project").expect("recent parent");
        assert_eq!(buffer[(path_x, path_y)].fg, theme.text_dim);
    }
}
