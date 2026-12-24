use std::collections::HashSet;
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io;
use std::path::PathBuf;

use crate::browser::BrowserState;
use crate::markdown::StyledLine;
use crate::theme::Theme;

#[allow(dead_code)]
pub struct PickerState<T> {
    pub items: Vec<T>,
    pub selected: usize,
    pub scroll: usize,
}

impl<T> PickerState<T> {
    pub fn new(items: Vec<T>, initial_selected: usize) -> Self {
        Self {
            selected: initial_selected.min(items.len().saturating_sub(1)),
            items,
            scroll: 0,
        }
    }

    pub fn select_next(&mut self) {
        if !self.items.is_empty() {
            self.selected = (self.selected + 1) % self.items.len();
        }
    }

    pub fn select_prev(&mut self) {
        if !self.items.is_empty() {
            self.selected = if self.selected == 0 {
                self.items.len() - 1
            } else {
                self.selected - 1
            };
        }
    }

    pub fn select_first(&mut self) {
        self.selected = 0;
        self.scroll = 0;
    }

    pub fn select_last(&mut self) {
        if !self.items.is_empty() {
            self.selected = self.items.len() - 1;
        }
    }

    pub fn selected_item(&self) -> Option<&T> {
        self.items.get(self.selected)
    }

    #[allow(dead_code)]
    pub fn adjust_scroll(&mut self, visible_height: usize) {
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + visible_height {
            self.scroll = self.selected.saturating_sub(visible_height - 1);
        }
    }
}

pub enum AppMode {
    Reader,
    Search,
    FilePicker,
    ThemePicker {
        /// Theme active when the picker opened, restored on Esc.
        original_index: usize,
        filter: String,
        /// Indices into `AppState::themes` matching `filter`, in catalog order.
        filtered: Vec<usize>,
        /// Position in `filtered`.
        selected: usize,
    },
    FilterPicker { picker: PickerState<String>, filter: String },
    TableOfContents { picker: PickerState<(String, usize, u8)> },
    BookmarkList { picker: PickerState<(usize, String)> },
    Help,
}

pub struct Tab {
    pub content: String,
    pub file_path: Option<PathBuf>,
    pub scroll: usize,
    pub cursor: usize,
    pub total_lines: usize,
    pub visible_height: usize,
    pub file_updated: bool,
    pub filter_tasks: bool,
    pub tag_filter: Option<String>,
    pub bookmarks: Vec<usize>,
    pub bookmark_current: usize,
    pub folded_headings: HashSet<usize>,
    pub search_query: String,
    pub search_matches: Vec<usize>,
    pub search_current: usize,
    pub cached_lines: Vec<StyledLine<'static>>,
    pub cache_content_hash: u64,
    pub cache_theme: Theme,
    pub cache_width: u16,
    pub cache_filter: bool,
}

impl Tab {
    pub fn new(file_path: PathBuf, content: String, theme: Theme) -> Self {
        Self {
            content,
            file_path: Some(file_path),
            scroll: 0,
            cursor: 0,
            total_lines: 0,
            visible_height: 0,
            file_updated: false,
            filter_tasks: false,
            tag_filter: None,
            bookmarks: Vec::new(),
            bookmark_current: 0,
            folded_headings: HashSet::new(),
            search_query: String::new(),
            search_matches: Vec::new(),
            search_current: 0,
            cached_lines: Vec::new(),
            cache_content_hash: 0,
            cache_theme: theme,
            cache_width: 0,
            cache_filter: false,
        }
    }

    pub fn new_stdin(content: String, theme: Theme) -> Self {
        Self {
            content,
            file_path: None,
            scroll: 0,
            cursor: 0,
            total_lines: 0,
            visible_height: 0,
            file_updated: false,
            filter_tasks: false,
            tag_filter: None,
            bookmarks: Vec::new(),
            bookmark_current: 0,
            folded_headings: HashSet::new(),
            search_query: String::new(),
            search_matches: Vec::new(),
            search_current: 0,
            cached_lines: Vec::new(),
            cache_content_hash: 0,
            cache_theme: theme,
            cache_width: 0,
            cache_filter: false,
        }
    }

    fn empty(theme: Theme) -> Self {
        Self {
            content: String::new(),
            file_path: None,
            scroll: 0,
            cursor: 0,
            total_lines: 0,
            visible_height: 0,
            file_updated: false,
            filter_tasks: false,
            tag_filter: None,
            bookmarks: Vec::new(),
            bookmark_current: 0,
            folded_headings: HashSet::new(),
            search_query: String::new(),
            search_matches: Vec::new(),
            search_current: 0,
            cached_lines: Vec::new(),
            cache_content_hash: 0,
            cache_theme: theme,
            cache_width: 0,
            cache_filter: false,
        }
    }

    fn content_hash(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        self.content.hash(&mut hasher);
        hasher.finish()
    }

    pub fn get_parsed_lines(&mut self, width: u16, theme: Theme) -> &[StyledLine<'static>] {
        let hash = self.content_hash();
        if hash != self.cache_content_hash
            || theme != self.cache_theme
            || width != self.cache_width
            || self.filter_tasks != self.cache_filter
        {
            let mut lines = crate::markdown::parse_markdown(&self.content, theme, width);
            if self.filter_tasks {
                lines = filter_task_lines(lines);
            }
            self.cached_lines = lines;
            self.cache_content_hash = hash;
            self.cache_theme = theme;
            self.cache_width = width;
            self.cache_filter = self.filter_tasks;
        }
        &self.cached_lines
    }

    /// Walk back to the first visible line that shares the same source_line
    /// (i.e. the start of a wrapped task/list item group).
    fn logical_line_start(&self, indices: &[usize], visible_idx: usize) -> usize {
        let src = match indices
            .get(visible_idx)
            .and_then(|&i| self.cached_lines.get(i).and_then(|sl| sl.source_line))
        {
            Some(s) => s,
            None => return visible_idx,
        };
        let mut j = visible_idx;
        while j > 0 {
            let prev = indices[j - 1];
            if self.cached_lines.get(prev).and_then(|sl| sl.source_line) != Some(src) {
                break;
            }
            j -= 1;
        }
        j
    }

    /// Walk forward to the last visible line that shares the same source_line.
    fn logical_line_end(&self, indices: &[usize], visible_idx: usize) -> usize {
        let src = match indices
            .get(visible_idx)
            .and_then(|&i| self.cached_lines.get(i).and_then(|sl| sl.source_line))
        {
            Some(s) => s,
            None => return visible_idx,
        };
        let mut j = visible_idx;
        while j + 1 < indices.len() {
            let next = indices[j + 1];
            if self.cached_lines.get(next).and_then(|sl| sl.source_line) != Some(src) {
                break;
            }
            j += 1;
        }
        j
    }

    pub fn cursor_down(&mut self, n: usize) {
        let indices = self.visible_line_indices();
        if indices.is_empty() {
            return;
        }
        let max = indices.len() - 1;
        let mut cursor = self.cursor.min(max);
        for _ in 0..n {
            let end = self.logical_line_end(&indices, cursor);
            if end >= max {
                cursor = max;
                break;
            }
            cursor = end + 1;
        }
        self.cursor = self.logical_line_start(&indices, cursor);
        self.ensure_cursor_visible();
    }

    pub fn cursor_up(&mut self, n: usize) {
        let indices = self.visible_line_indices();
        if indices.is_empty() {
            return;
        }
        let mut cursor = self.cursor.min(indices.len() - 1);
        for _ in 0..n {
            let start = self.logical_line_start(&indices, cursor);
            if start == 0 {
                cursor = 0;
                break;
            }
            cursor = self.logical_line_start(&indices, start - 1);
        }
        self.cursor = cursor;
        self.ensure_cursor_visible();
    }

    pub fn cursor_top(&mut self) {
        self.cursor = 0;
        self.scroll = 0;
    }

    pub fn cursor_bottom(&mut self) {
        self.cursor = self.total_lines.saturating_sub(1);
        self.scroll = self.total_lines.saturating_sub(self.visible_height);
    }

    pub fn page_down(&mut self) {
        let max_scroll = self.total_lines.saturating_sub(self.visible_height);
        self.scroll = self.scroll.saturating_add(self.visible_height).min(max_scroll);
        self.cursor = self.scroll;
    }

    pub fn page_up(&mut self) {
        self.scroll = self.scroll.saturating_sub(self.visible_height);
        self.cursor = self.scroll + self.visible_height.saturating_sub(1);
        let max = self.total_lines.saturating_sub(1);
        self.cursor = self.cursor.min(max);
    }

    pub fn scroll_viewport(&mut self, n: usize, down: bool) {
        let max_scroll = self.total_lines.saturating_sub(self.visible_height);
        if down {
            self.scroll = self.scroll.saturating_add(n).min(max_scroll);
        } else {
            self.scroll = self.scroll.saturating_sub(n);
        }
        if self.cursor < self.scroll {
            self.cursor = self.scroll;
        } else if self.cursor >= self.scroll + self.visible_height {
            self.cursor = self.scroll + self.visible_height - 1;
        }
    }

    pub fn ensure_cursor_visible(&mut self) {
        if self.cursor < self.scroll {
            self.scroll = self.cursor;
        } else if self.cursor >= self.scroll + self.visible_height {
            self.scroll = self.cursor.saturating_sub(self.visible_height - 1);
        }
    }

    pub fn toggle_checkbox(&mut self) -> bool {
        let idx = match self.cursor_line_idx() {
            Some(i) => i,
            None => return false,
        };
        let source_line = match self.cached_lines.get(idx) {
            Some(sl) => match sl.source_line {
                Some(n) => n,
                None => return false,
            },
            None => return false,
        };

        let mut content_lines: Vec<String> = self.content.lines().map(String::from).collect();
        if source_line >= content_lines.len() {
            return false;
        }

        let line = &content_lines[source_line];
        let toggled = if let Some(pos) = line.find("- [ ] ") {
            let mut new = line.clone();
            new.replace_range(pos..pos + 6, "- [x] ");
            new
        } else if let Some(pos) = line.find("- [x] ") {
            let mut new = line.clone();
            new.replace_range(pos..pos + 6, "- [ ] ");
            new
        } else if let Some(pos) = line.find("- [X] ") {
            let mut new = line.clone();
            new.replace_range(pos..pos + 6, "- [ ] ");
            new
        } else {
            return false;
        };

        content_lines[source_line] = toggled;
        let had_trailing_newline = self.content.ends_with('\n');
        self.content = content_lines.join("\n");
        if had_trailing_newline {
            self.content.push('\n');
        }

        if let Some(ref path) = self.file_path {
            let _ = fs::write(path, &self.content);
        }

        self.cache_content_hash = 0;
        true
    }

    pub fn next_task(&mut self) {
        let indices = self.visible_line_indices();
        let len = indices.len();
        if len == 0 {
            return;
        }
        let start = self.cursor + 1;
        for i in 0..len {
            let display_idx = (start + i) % len;
            let line_idx = indices[display_idx];
            if let Some(sl) = self.cached_lines.get(line_idx) {
                if let Some(src) = sl.source_line {
                    let line = self.content.lines().nth(src).unwrap_or("");
                    if line.contains("- [ ] ") {
                        self.cursor = display_idx;
                        self.ensure_cursor_visible();
                        return;
                    }
                }
            }
        }
    }

    pub fn prev_task(&mut self) {
        let indices = self.visible_line_indices();
        let len = indices.len();
        if len == 0 {
            return;
        }
        for i in 1..=len {
            let display_idx = (self.cursor + len - i) % len;
            let line_idx = indices[display_idx];
            if let Some(sl) = self.cached_lines.get(line_idx) {
                if let Some(src) = sl.source_line {
                    let line = self.content.lines().nth(src).unwrap_or("");
                    if line.contains("- [ ] ") {
                        self.cursor = display_idx;
                        self.ensure_cursor_visible();
                        return;
                    }
                }
            }
        }
    }

    fn cursor_line_idx(&self) -> Option<usize> {
        let indices = self.visible_line_indices();
        indices.get(self.cursor).copied()
    }

    /// Display positions of headings, in document order. Headings are always
    /// visible (folding only hides body text), so this covers every heading.
    fn visible_heading_positions(&self) -> Vec<usize> {
        self.visible_line_indices()
            .iter()
            .enumerate()
            .filter(|&(_, &line_idx)| {
                self.cached_lines
                    .get(line_idx)
                    .is_some_and(|sl| sl.heading_level.is_some())
            })
            .map(|(display_idx, _)| display_idx)
            .collect()
    }

    /// Move the cursor to the next heading. Stays put after the last one.
    pub fn next_heading(&mut self) {
        let cursor = self.cursor;
        if let Some(&target) = self
            .visible_heading_positions()
            .iter()
            .find(|&&display_idx| display_idx > cursor)
        {
            self.cursor = target;
            self.ensure_cursor_visible();
        }
    }

    /// Move the cursor to the previous heading. From inside a section this is
    /// that section's own heading; on a heading it is the one before.
    pub fn prev_heading(&mut self) {
        let cursor = self.cursor;
        if let Some(&target) = self
            .visible_heading_positions()
            .iter()
            .rev()
            .find(|&&display_idx| display_idx < cursor)
        {
            self.cursor = target;
            self.ensure_cursor_visible();
        }
    }

    pub fn toggle_fold(&mut self) {
        if let Some(idx) = self.cursor_line_idx() {
            if let Some(sl) = self.cached_lines.get(idx) {
                if sl.heading_text.is_some() {
                    if !self.folded_headings.remove(&idx) {
                        self.folded_headings.insert(idx);
                    }
                }
            }
        }
    }

    pub fn fold_all(&mut self) {
        for (i, sl) in self.cached_lines.iter().enumerate() {
            if sl.heading_level.is_some() && sl.heading_text.is_some() {
                self.folded_headings.insert(i);
            }
        }
    }

    pub fn unfold_all(&mut self) {
        self.folded_headings.clear();
    }

    pub fn visible_line_indices(&self) -> Vec<usize> {
        let no_folds = self.folded_headings.is_empty();
        let no_tag_filter = self.tag_filter.is_none();

        if no_folds && no_tag_filter {
            return (0..self.cached_lines.len()).collect();
        }

        // When tag filtering, pre-compute which lines belong to a group containing the tag.
        // A "group" is consecutive non-blank, non-heading lines (e.g. a word-wrapped list item).
        // If any line in a group has the tag, all lines in that group should be visible.
        let tagged_group = if let Some(ref tag) = self.tag_filter {
            let mut membership = vec![false; self.cached_lines.len()];
            let mut group_start: Option<usize> = None;
            let mut group_has_tag = false;

            for (i, sl) in self.cached_lines.iter().enumerate() {
                if sl.is_blank || sl.heading_level.is_some() {
                    if let Some(start) = group_start.take() {
                        if group_has_tag {
                            for j in start..i {
                                membership[j] = true;
                            }
                        }
                        group_has_tag = false;
                    }
                } else {
                    // A new list item starts a new group
                    if sl.is_list_item_start && group_start.is_some() {
                        let start = group_start.take().unwrap();
                        if group_has_tag {
                            for j in start..i {
                                membership[j] = true;
                            }
                        }
                        group_has_tag = false;
                    }
                    if group_start.is_none() {
                        group_start = Some(i);
                    }
                    if sl.tags.contains(tag) {
                        group_has_tag = true;
                    }
                }
            }
            if let Some(start) = group_start.take() {
                if group_has_tag {
                    for j in start..self.cached_lines.len() {
                        membership[j] = true;
                    }
                }
            }
            membership
        } else {
            Vec::new()
        };

        let mut indices = Vec::new();
        let mut current_heading_folded = false;
        let mut kept_blank_after_fold = false;

        for (i, sl) in self.cached_lines.iter().enumerate() {
            if sl.heading_level.is_some() {
                // Headings are always shown
                indices.push(i);
                current_heading_folded = sl.heading_text.is_some()
                    && self.folded_headings.contains(&i);
                kept_blank_after_fold = false;
            } else if current_heading_folded {
                if sl.is_blank && !kept_blank_after_fold {
                    indices.push(i);
                    kept_blank_after_fold = true;
                }
            } else if self.tag_filter.is_some() {
                // Tag filter active — show lines belonging to a tagged group, or blanks for spacing
                if tagged_group.get(i).copied().unwrap_or(false) {
                    indices.push(i);
                } else if sl.is_blank {
                    // Keep blanks only if the previous visible line was in a tagged group or a heading
                    if indices.last().map_or(false, |&prev| {
                        tagged_group.get(prev).copied().unwrap_or(false)
                            || self.cached_lines.get(prev).map_or(false, |p| p.is_heading)
                    }) {
                        indices.push(i);
                    }
                }
            } else {
                indices.push(i);
            }
        }

        // When tag filtering, remove trailing blanks and consecutive blanks
        if self.tag_filter.is_some() {
            indices.dedup_by(|b, a| {
                self.cached_lines.get(*a).map_or(false, |la| la.is_blank)
                    && self.cached_lines.get(*b).map_or(false, |lb| lb.is_blank)
            });
            while indices.last().map_or(false, |&i| self.cached_lines.get(i).map_or(false, |l| l.is_blank)) {
                indices.pop();
            }
        }

        indices
    }

    pub fn toggle_bookmark(&mut self) {
        let pos = self.cursor;
        if let Some(idx) = self.bookmarks.iter().position(|&b| b == pos) {
            self.bookmarks.remove(idx);
            if self.bookmark_current >= self.bookmarks.len() && self.bookmark_current > 0 {
                self.bookmark_current = self.bookmarks.len() - 1;
            }
        } else {
            self.bookmarks.push(pos);
            self.bookmarks.sort();
        }
    }

    pub fn next_bookmark(&mut self) {
        if self.bookmarks.is_empty() {
            return;
        }
        // Find next bookmark after cursor
        if let Some(idx) = self.bookmarks.iter().position(|&b| b > self.cursor) {
            self.bookmark_current = idx;
        } else {
            self.bookmark_current = 0; // wrap around
        }
        self.cursor = self.bookmarks[self.bookmark_current];
        self.ensure_cursor_visible();
    }

    pub fn prev_bookmark(&mut self) {
        if self.bookmarks.is_empty() {
            return;
        }
        // Find previous bookmark before cursor
        if let Some(idx) = self.bookmarks.iter().rposition(|&b| b < self.cursor) {
            self.bookmark_current = idx;
        } else {
            self.bookmark_current = self.bookmarks.len() - 1; // wrap around
        }
        self.cursor = self.bookmarks[self.bookmark_current];
        self.ensure_cursor_visible();
    }

    /// Collect all unique tags from cached lines, sorted.
    pub fn collect_tags(&self) -> Vec<String> {
        let mut tags: Vec<String> = self.cached_lines.iter()
            .flat_map(|sl| sl.tags.iter().cloned())
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        tags.sort();
        tags
    }

    pub fn set_tag_filter(&mut self, tag: String) {
        self.tag_filter = Some(tag);
        self.cursor = 0;
        self.scroll = 0;
    }


    pub fn open_search(&mut self) {
        self.search_query.clear();
        self.search_matches.clear();
        self.search_current = 0;
    }

    pub fn close_search(&mut self) {
        self.search_query.clear();
        self.search_matches.clear();
        self.search_current = 0;
    }

    /// Recompute search matches as display-line indices (positions in
    /// `visible_line_indices()`), so they can be used directly as cursor values.
    /// Matching runs against the rendered text, the same text that
    /// `highlight_search` highlights.
    pub fn update_search(&mut self) {
        self.search_matches.clear();
        self.search_current = 0;
        if self.search_query.is_empty() {
            return;
        }
        let query_lower = self.search_query.to_lowercase();
        for (display_idx, &line_idx) in self.visible_line_indices().iter().enumerate() {
            let Some(styled) = self.cached_lines.get(line_idx) else {
                continue;
            };
            let text: String = styled
                .line
                .spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect();
            if text.to_lowercase().contains(&query_lower) {
                self.search_matches.push(display_idx);
            }
        }
    }

    pub fn search_next(&mut self) {
        if self.search_matches.is_empty() {
            return;
        }
        self.search_current = (self.search_current + 1) % self.search_matches.len();
        self.scroll_to_match();
    }

    pub fn search_prev(&mut self) {
        if self.search_matches.is_empty() {
            return;
        }
        if self.search_current == 0 {
            self.search_current = self.search_matches.len() - 1;
        } else {
            self.search_current -= 1;
        }
        self.scroll_to_match();
    }

    pub fn search_first(&mut self) {
        if !self.search_matches.is_empty() {
            if let Some(idx) = self
                .search_matches
                .iter()
                .position(|&line| line >= self.cursor)
            {
                self.search_current = idx;
            } else {
                self.search_current = 0;
            }
            self.scroll_to_match();
        }
    }

    fn scroll_to_match(&mut self) {
        if let Some(&line) = self.search_matches.get(self.search_current) {
            self.cursor = line;
            self.scroll = line.saturating_sub(self.visible_height / 3);
        }
    }
}

pub struct AppState {
    pub mode: AppMode,
    pub tabs: Vec<Tab>,
    pub active_tab: usize,
    pub theme: Theme,
    pub theme_index: usize,
    pub themes: Vec<(String, Theme)>,
    pub browser: BrowserState,
    pub scrollbar: bool,
}

impl AppState {
    pub fn new_picker(dir: PathBuf, theme_index: usize, themes: Vec<(String, Theme)>, scrollbar: bool) -> Self {
        let theme = themes[theme_index].1;
        Self {
            mode: AppMode::FilePicker,
            tabs: vec![Tab::empty(theme)],
            active_tab: 0,
            theme,
            theme_index,
            themes,
            browser: BrowserState::new(dir),
            scrollbar,
        }
    }

    pub fn new_reader(file_path: PathBuf, content: String, theme_index: usize, themes: Vec<(String, Theme)>, scrollbar: bool) -> Self {
        let theme = themes[theme_index].1;
        let browser_dir = file_path
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));
        Self {
            mode: AppMode::Reader,
            tabs: vec![Tab::new(file_path, content, theme)],
            active_tab: 0,
            theme,
            theme_index,
            themes,
            browser: BrowserState::new(browser_dir),
            scrollbar,
        }
    }

    pub fn new_stdin(content: String, theme_index: usize, themes: Vec<(String, Theme)>, scrollbar: bool) -> Self {
        let theme = themes[theme_index].1;
        let dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        Self {
            mode: AppMode::Reader,
            tabs: vec![Tab::new_stdin(content, theme)],
            active_tab: 0,
            theme,
            theme_index,
            themes,
            browser: BrowserState::new(dir),
            scrollbar,
        }
    }

    /// Access the active tab.
    pub fn tab(&self) -> &Tab {
        &self.tabs[self.active_tab]
    }

    /// Access the active tab mutably.
    pub fn tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active_tab]
    }

    /// Open a file in a new tab, or switch to it if already open.
    pub fn open_file(&mut self, path: PathBuf) -> io::Result<()> {
        // Check if already open
        if let Some(idx) = self.tabs.iter().position(|t| t.file_path.as_ref() == Some(&path)) {
            crate::recent::record(&path);
            self.active_tab = idx;
            self.mode = AppMode::Reader;
            return Ok(());
        }
        let content = fs::read_to_string(&path)?;
        crate::recent::record(&path);
        // Replace the placeholder tab (empty, no file) if it's the only one
        if self.tabs.len() == 1 && self.tabs[0].file_path.is_none() {
            self.tabs[0] = Tab::new(path, content, self.theme);
            self.active_tab = 0;
        } else {
            let tab = Tab::new(path, content, self.theme);
            self.tabs.push(tab);
            self.active_tab = self.tabs.len() - 1;
        }
        self.mode = AppMode::Reader;
        Ok(())
    }

    pub fn next_tab(&mut self) {
        if self.tabs.len() > 1 {
            self.active_tab = (self.active_tab + 1) % self.tabs.len();
        }
    }

    pub fn prev_tab(&mut self) {
        if self.tabs.len() > 1 {
            if self.active_tab == 0 {
                self.active_tab = self.tabs.len() - 1;
            } else {
                self.active_tab -= 1;
            }
        }
    }

    pub fn close_tab(&mut self) {
        if self.tabs.len() > 1 {
            self.tabs.remove(self.active_tab);
            if self.active_tab >= self.tabs.len() {
                self.active_tab = self.tabs.len() - 1;
            }
        }
    }

    pub fn open_toc(&mut self) {
        let tab = &self.tabs[self.active_tab];
        let indices = tab.visible_line_indices();
        let mut entries = Vec::new();
        for (display_idx, &line_idx) in indices.iter().enumerate() {
            if let Some(sl) = tab.cached_lines.get(line_idx) {
                if let (Some(level), Some(text)) = (sl.heading_level, &sl.heading_text) {
                    entries.push((text.clone(), display_idx, level));
                }
            }
        }
        if entries.is_empty() {
            return;
        }
        let cursor = tab.cursor;
        let selected = entries.iter()
            .rposition(|(_, idx, _)| *idx <= cursor)
            .unwrap_or(0);
        self.mode = AppMode::TableOfContents { picker: PickerState::new(entries, selected) };
    }

    pub fn toc_confirm(&mut self) {
        if let AppMode::TableOfContents { ref picker } = self.mode {
            let display_idx = picker.selected_item().map(|(_, idx, _)| *idx);
            if let Some(idx) = display_idx {
                let tab = self.tab_mut();
                tab.cursor = idx;
                tab.ensure_cursor_visible();
            }
            self.mode = AppMode::Reader;
        }
    }

    pub fn toc_cancel(&mut self) {
        if matches!(self.mode, AppMode::TableOfContents { .. }) {
            self.mode = AppMode::Reader;
        }
    }

    pub fn open_bookmark_list(&mut self) {
        let tab = &self.tabs[self.active_tab];
        if tab.bookmarks.is_empty() {
            return;
        }
        let indices = tab.visible_line_indices();
        let entries: Vec<(usize, String)> = tab.bookmarks.iter().map(|&pos| {
            let text = indices.get(pos)
                .and_then(|&line_idx| tab.cached_lines.get(line_idx))
                .map(|sl| {
                    sl.line.spans.iter()
                        .map(|s| s.content.as_ref())
                        .collect::<String>()
                })
                .unwrap_or_default();
            // Truncate by characters, not bytes, so multi-byte text can't panic.
            let truncated = if text.chars().count() > 50 {
                format!("{}…", text.chars().take(49).collect::<String>())
            } else {
                text
            };
            (pos, truncated.trim().to_string())
        }).collect();
        let cursor = tab.cursor;
        let selected = tab.bookmarks.iter()
            .rposition(|&b| b <= cursor)
            .unwrap_or(0);
        self.mode = AppMode::BookmarkList { picker: PickerState::new(entries, selected) };
    }

    pub fn bookmark_list_confirm(&mut self) {
        if let AppMode::BookmarkList { ref picker } = self.mode {
            let pos = picker.selected_item().map(|(p, _)| *p);
            if let Some(cursor) = pos {
                let tab = self.tab_mut();
                tab.cursor = cursor;
                tab.ensure_cursor_visible();
            }
            self.mode = AppMode::Reader;
        }
    }

    pub fn bookmark_list_cancel(&mut self) {
        if matches!(self.mode, AppMode::BookmarkList { .. }) {
            self.mode = AppMode::Reader;
        }
    }

    /// Collect all file paths from open tabs (for the file watcher).
    pub fn tab_file_paths(&self) -> Vec<PathBuf> {
        self.tabs
            .iter()
            .filter_map(|t| t.file_path.clone())
            .collect()
    }

    pub fn cycle_tag_filter(&mut self) {
        let tags = self.tab().collect_tags();
        if tags.is_empty() {
            return;
        }
        let current = self.tab().tag_filter.clone();
        let next = match current {
            None => Some(tags[0].clone()),
            Some(ref tag) => {
                match tags.iter().position(|t| t == tag) {
                    Some(i) if i + 1 < tags.len() => Some(tags[i + 1].clone()),
                    _ => None, // wrap back to no filter
                }
            }
        };
        let tab = self.tab_mut();
        match next {
            Some(tag) => tab.set_tag_filter(tag),
            None => {
                tab.tag_filter = None;
                tab.cursor = 0;
                tab.scroll = 0;
            }
        }
    }

    pub fn open_label_picker(&mut self) {
        let tags = self.tab().collect_tags();
        if tags.is_empty() {
            return;
        }
        let mut options: Vec<String> = vec!["None".to_string()];
        for tag in tags {
            options.push(tag);
        }
        let selected = if let Some(ref tag) = self.tab().tag_filter {
            options.iter().position(|o| o == tag).unwrap_or(0)
        } else {
            0
        };
        self.mode = AppMode::FilterPicker {
            picker: PickerState::new(options, selected),
            filter: String::new(),
        };
    }

    /// Rebuild the filter picker items based on the current filter string.
    pub fn update_label_filter(&mut self) {
        if let AppMode::FilterPicker { ref mut picker, ref filter } = self.mode {
            let tags = self.tabs[self.active_tab].collect_tags();
            if filter.is_empty() {
                let mut options = vec!["None".to_string()];
                options.extend(tags);
                picker.items = options;
            } else {
                use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
                use nucleo_matcher::{Config, Matcher, Utf32Str};
                let pattern = Pattern::parse(filter, CaseMatching::Ignore, Normalization::Smart);
                let mut matcher = Matcher::new(Config::DEFAULT);
                let mut buf = Vec::new();
                let mut scored: Vec<(String, u32)> = tags.into_iter()
                    .filter_map(|tag| {
                        let haystack = Utf32Str::new(&tag, &mut buf);
                        pattern.score(haystack, &mut matcher).map(|s| (tag, s))
                    })
                    .collect();
                scored.sort_by(|a, b| b.1.cmp(&a.1));
                picker.items = scored.into_iter().map(|(t, _)| t).collect();
            }
            picker.selected = 0;
        }
    }

    pub fn label_picker_confirm(&mut self) {
        if let AppMode::FilterPicker { ref picker, .. } = self.mode {
            let option = picker.selected_item().cloned();
            if let Some(option) = option {
                let tab = self.tab_mut();
                if option == "None" {
                    tab.tag_filter = None;
                    tab.cursor = 0;
                    tab.scroll = 0;
                } else {
                    tab.set_tag_filter(option);
                }
            }
            self.mode = AppMode::Reader;
        }
    }

    pub fn label_picker_cancel(&mut self) {
        if matches!(self.mode, AppMode::FilterPicker { .. }) {
            self.mode = AppMode::Reader;
        }
    }

    pub fn open_theme_picker(&mut self) {
        match self.mode {
            AppMode::ThemePicker { .. } | AppMode::Help => return,
            _ => {}
        }
        self.mode = AppMode::ThemePicker {
            original_index: self.theme_index,
            filter: String::new(),
            filtered: (0..self.themes.len()).collect(),
            selected: self.theme_index,
        };
    }

    /// Keep themes whose name contains every typed word ("night moon" finds
    /// "tokyo night moon"), ignoring case. With the filter cleared, the
    /// highlight returns to the theme that was active when the picker opened.
    pub fn theme_picker_rebuild(&mut self) {
        let AppMode::ThemePicker {
            original_index,
            ref filter,
            ref mut filtered,
            ref mut selected,
        } = self.mode
        else {
            return;
        };
        let terms: Vec<String> = filter.split_whitespace().map(str::to_lowercase).collect();
        *filtered = self
            .themes
            .iter()
            .enumerate()
            .filter(|(_, (name, _))| {
                let name = name.to_lowercase();
                terms.iter().all(|term| name.contains(term))
            })
            .map(|(index, _)| index)
            .collect();
        *selected = if filter.trim().is_empty() {
            filtered
                .iter()
                .position(|&index| index == original_index)
                .unwrap_or(0)
        } else {
            0
        };
        self.theme_picker_preview();
    }

    pub fn theme_picker_push(&mut self, c: char) {
        if let AppMode::ThemePicker { ref mut filter, .. } = self.mode {
            filter.push(c);
            self.theme_picker_rebuild();
        }
    }

    pub fn theme_picker_pop(&mut self) {
        if let AppMode::ThemePicker { ref mut filter, .. } = self.mode {
            filter.pop();
            self.theme_picker_rebuild();
        }
    }

    pub fn theme_picker_move_up(&mut self) {
        if let AppMode::ThemePicker { ref mut selected, .. } = self.mode {
            *selected = selected.saturating_sub(1);
            self.theme_picker_preview();
        }
    }

    pub fn theme_picker_move_down(&mut self) {
        if let AppMode::ThemePicker { ref filtered, ref mut selected, .. } = self.mode {
            if !filtered.is_empty() {
                *selected = (*selected + 1).min(filtered.len() - 1);
            }
            self.theme_picker_preview();
        }
    }

    /// Apply the highlighted theme as a live preview. With no matches, show
    /// the original theme rather than whatever was last highlighted.
    fn theme_picker_preview(&mut self) {
        if let AppMode::ThemePicker { original_index, ref filtered, selected, .. } = self.mode {
            let index = filtered.get(selected).copied().unwrap_or(original_index);
            self.theme_picker_select(index);
        }
    }

    pub fn theme_picker_select(&mut self, index: usize) {
        self.theme_index = index;
        self.theme = self.themes[index].1;
    }

    /// Keep the highlighted theme. With no matches, keep the original.
    pub fn theme_picker_confirm(&mut self) {
        if matches!(self.mode, AppMode::ThemePicker { .. }) {
            self.theme_picker_preview();
            self.mode = AppMode::Reader;
        }
    }

    pub fn theme_picker_cancel(&mut self) {
        if let AppMode::ThemePicker { original_index, .. } = self.mode {
            self.theme_index = original_index;
            self.theme = self.themes[original_index].1;
            self.mode = AppMode::Reader;
        }
    }

    pub fn open_help(&mut self) {
        match self.mode {
            AppMode::ThemePicker { .. } | AppMode::Help => return,
            _ => {}
        }
        self.mode = AppMode::Help;
    }

    pub fn close_help(&mut self) {
        if matches!(self.mode, AppMode::Help) {
            self.mode = AppMode::Reader;
        }
    }
}

/// Filter parsed lines to only unchecked tasks and their heading context.
/// All headings are shown. A blank line separates each section.
fn filter_task_lines(lines: Vec<StyledLine<'static>>) -> Vec<StyledLine<'static>> {
    let mut result: Vec<StyledLine<'static>> = Vec::new();

    for sl in lines {
        if sl.is_heading {
            // Ensure a blank line before each heading (except the first)
            if !result.is_empty() && !result.last().map_or(true, |l| l.is_blank) {
                result.push(StyledLine {
                    line: ratatui::text::Line::default(),
                    is_blank: true,
                    is_heading: false,
                    heading_level: None,
                    heading_text: None,
                    source_line: None,
                    tags: Vec::new(),
                    link_url: None,
                    is_list_item_start: false,
                });
            }
            result.push(sl);
            // Blank line after heading
            result.push(StyledLine {
                line: ratatui::text::Line::default(),
                is_blank: true,
                is_heading: false,
                heading_level: None,
                heading_text: None,
                source_line: None,
                tags: Vec::new(),
                link_url: None,
                is_list_item_start: false,
            });
        } else if sl.source_line.is_some() {
            // Check the marker span (first span) for unchecked status
            let is_unchecked = sl.line.spans.first()
                .map_or(false, |s| s.content.contains("[ ]"));
            if is_unchecked {
                result.push(sl);
            }
        }
    }

    // Remove trailing blank lines
    while result.last().map_or(false, |l| l.is_blank) {
        result.pop();
    }

    result
}

#[cfg(test)]
mod tests {
    use super::{AppMode, AppState, Tab};
    use crate::theme::default_theme;

    fn searchable_tab() -> Tab {
        let mut tab = Tab::new_stdin(
            "needle first\none\ntwo\nneedle nearest\nfour\nneedle last\nsix\nseven".into(),
            default_theme(),
        );
        let _ = tab.get_parsed_lines(80, default_theme());
        tab.search_query = "needle".into();
        tab.update_search();
        tab
    }

    fn rendered_tab(content: &str) -> Tab {
        let mut tab = Tab::new_stdin(content.into(), default_theme());
        let _ = tab.get_parsed_lines(80, default_theme());
        tab.visible_height = 20;
        tab.total_lines = tab.visible_line_indices().len();
        tab
    }

    fn display_text(tab: &Tab, display_idx: usize) -> String {
        let line_idx = tab.visible_line_indices()[display_idx];
        tab.cached_lines[line_idx]
            .line
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect()
    }

    #[test]
    fn search_lands_on_matching_rendered_line() {
        // Headings, list items, and blank lines make source line numbers and
        // display positions diverge.
        let mut tab = rendered_tab("# Title\nintro\n- a\n- b\nneedle here\n");
        tab.search_query = "needle".into();
        tab.update_search();
        tab.search_first();

        assert!(display_text(&tab, tab.cursor).contains("needle here"));
    }

    #[test]
    fn heading_navigation_steps_through_visible_headings() {
        let mut tab = rendered_tab("# A\n\nalpha\n\n## A1\n\nbeta\n\n# B\n\ngamma\n");
        let heading_at = |tab: &Tab, name: &str| {
            tab.visible_line_indices()
                .iter()
                .position(|&i| tab.cached_lines[i].heading_text.as_deref() == Some(name))
                .unwrap()
        };
        let (a, a1, b) = (heading_at(&tab, "A"), heading_at(&tab, "A1"), heading_at(&tab, "B"));

        tab.cursor = a;
        tab.next_heading();
        assert_eq!(tab.cursor, a1);
        tab.next_heading();
        assert_eq!(tab.cursor, b);
        tab.next_heading();
        assert_eq!(tab.cursor, b, "stays on the last heading");

        // From body text, `{` goes to the heading of the current section.
        tab.cursor = b + 2;
        assert!(display_text(&tab, tab.cursor).contains("gamma"));
        tab.prev_heading();
        assert_eq!(tab.cursor, b);
        tab.prev_heading();
        assert_eq!(tab.cursor, a1);
        tab.prev_heading();
        tab.prev_heading();
        assert_eq!(tab.cursor, a, "stays on the first heading");

        // Folding hides body text but never headings (even subsections), so
        // `}` from a folded A still lands on A1, then B.
        let a_line = tab.visible_line_indices()[a];
        tab.folded_headings.insert(a_line);
        tab.cursor = a;
        tab.next_heading();
        assert_eq!(tab.cursor, heading_at(&tab, "A1"));
        tab.next_heading();
        assert_eq!(tab.cursor, heading_at(&tab, "B"));
    }

    #[test]
    fn search_respects_folded_sections() {
        let mut tab = rendered_tab("# A\n\nneedle in a\n\n# B\n\nneedle in b\n");
        let heading_a = tab
            .cached_lines
            .iter()
            .position(|line| line.heading_text.as_deref() == Some("A"))
            .unwrap();
        tab.folded_headings.insert(heading_a);
        tab.search_query = "needle".into();
        tab.update_search();

        assert_eq!(tab.search_matches.len(), 1);
        tab.search_first();
        assert!(display_text(&tab, tab.cursor).contains("needle in b"));
    }

    #[test]
    fn bookmark_list_truncates_multibyte_text_without_panicking() {
        // Byte 49 falls inside the two-byte `é`.
        let content = format!("{}é and more text after it\n", "a".repeat(48));
        let mut app = AppState::new_stdin(
            String::new(),
            0,
            vec![("test".into(), default_theme())],
            false,
        );
        app.tabs[0] = rendered_tab(&content);
        app.tab_mut().toggle_bookmark();

        app.open_bookmark_list();

        let AppMode::BookmarkList { ref picker } = app.mode else {
            panic!("bookmark list should open");
        };
        let (_, label) = picker.selected_item().unwrap();
        assert!(label.ends_with('…'));
        assert!(label.contains('é'));
    }

    #[test]
    fn search_starts_at_nearest_forward_match() {
        let mut tab = searchable_tab();
        tab.cursor = 2;

        tab.search_first();

        assert_eq!(tab.cursor, 3);
        assert_eq!(tab.search_current, 1);

        tab.cursor = 7;
        tab.search_first();
        assert_eq!(tab.cursor, 0);
        assert_eq!(tab.search_current, 0);
    }

    #[test]
    fn search_navigation_wraps_in_both_directions() {
        let mut tab = searchable_tab();
        tab.cursor = 3;
        tab.search_first();

        tab.search_next();
        assert_eq!(tab.cursor, 5);
        tab.search_next();
        assert_eq!(tab.cursor, 0);
        tab.search_prev();
        assert_eq!(tab.cursor, 5);
    }
}
