//! Rendering logic for the application
//!
//! This module contains all rendering logic including the main render loop,
//! view-specific rendering, and layout calculations.

use super::core::App;
use super::state::{HealthFilter, View};
use crate::tui::keybindings::calculate_footer_height;
use crate::tui::views::props::{Fetched, ListCursor, TextScroll, Watched};
use crate::tui::views::{self, *};
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::Style,
    text::Line,
    widgets::{Block, Borders, Paragraph},
};

impl App {
    /// Main render entry point
    ///
    /// Renders the entire TUI interface based on current application state
    pub fn render(&mut self, f: &mut Frame) {
        // Show splash screen for 1.5 seconds, then auto-dismiss
        if self.ui_state.show_splash {
            if let Some(start_time) = self.ui_state.splash_start_time {
                let elapsed = start_time.elapsed();
                tracing::debug!(
                    "Splash render check: elapsed={:?}ms, show_splash={}",
                    elapsed.as_millis(),
                    self.ui_state.show_splash
                );
                use crate::tui::constants::SPLASH_DISPLAY_MS;
                if elapsed >= std::time::Duration::from_millis(SPLASH_DISPLAY_MS) {
                    tracing::debug!(
                        "Splash screen auto-dismissing after {:?}ms",
                        elapsed.as_millis()
                    );
                    self.ui_state.show_splash = false;
                    self.ui_state.splash_start_time = None;
                } else {
                    tracing::debug!(
                        "Rendering splash screen (elapsed: {:?}ms)",
                        elapsed.as_millis()
                    );
                    let chunks = Layout::default()
                        .direction(Direction::Vertical)
                        .constraints([Constraint::Min(0)])
                        .split(f.area());
                    render_splash(f, chunks[0], &self.theme);
                    return;
                }
            } else {
                // Fallback: if start_time is None but show_splash is true, hide it
                tracing::warn!(
                    "Splash screen should show but splash_start_time is None - hiding splash"
                );
                self.ui_state.show_splash = false;
            }
        }

        let terminal_width = f.area().width;
        let terminal_height = f.area().height;
        let current_size = (terminal_width, terminal_height);

        // Only recalculate layout dimensions when terminal size changes
        // This prevents flickering/bouncing caused by per-frame recalculation
        let size_changed = self.ui_state.cached_terminal_size != Some(current_size);
        if size_changed {
            self.ui_state.cached_terminal_size = Some(current_size);

            // Calculate header height using EXACT same logic as header.rs
            // header.rs uses: left_area.width.saturating_sub(12) where left_area is 70% of total
            // We need to match this exactly to prevent mismatched wrapping calculations
            let header_left_width = {
                // Layout::split with Percentage(70) gives floor(width * 70 / 100)
                // but we need to account for potential rounding - use the same method
                let header_chunks = Layout::default()
                    .direction(Direction::Horizontal)
                    .constraints([Constraint::Percentage(70), Constraint::Percentage(30)])
                    .split(Rect::new(0, 0, terminal_width, 1));
                header_chunks[0].width
            };
            let available_width_for_resources = header_left_width.saturating_sub(12);

            // Header content lines:
            // 1. Context line (Context: xxx  Namespace: xxx)
            // 2. Flux9s | Total line
            // 3+ Resource type lines (variable based on wrapping)
            // +1 if filter is active (filter status line)
            // Plus 2 for borders
            let base_content_lines: u16 = 2; // Context line + Flux9s/Total line
            let filter_line: u16 =
                if !self.flux_filter().is_empty() || !self.view_state.kind_filter.is_all() {
                    1
                } else {
                    0
                };

            let resource_type_lines: u16 = {
                let counts = self.state().count_by_type();
                if counts.is_empty() {
                    1 // At least one line for "no resources"
                } else {
                    let mut lines: u16 = 1;
                    let mut current_len: usize = 11; // "Resources: " prefix

                    // Sort counts to match header.rs rendering order (alphabetical)
                    let mut type_counts: Vec<_> = counts.iter().collect();
                    type_counts.sort_by_key(|(resource_type, _)| *resource_type);

                    for (rt, count) in type_counts.iter() {
                        let part = format!("{}:{} ", rt, count);
                        // Match header.rs wrapping logic exactly (line 77-78)
                        if current_len + part.len() > available_width_for_resources as usize
                            && current_len > 11
                        {
                            lines += 1;
                            current_len = part.len();
                        } else {
                            current_len += part.len();
                        }
                    }
                    lines
                }
            };

            // Total content lines + 2 for borders
            let content_lines = base_content_lines + filter_line + resource_type_lines;
            // Minimum height for ASCII art + borders
            use crate::tui::constants::MIN_HEADER_HEIGHT;
            self.ui_state.cached_header_height = (content_lines + 2).max(MIN_HEADER_HEIGHT);
        }

        // The footer's hints depend on the current view, so its height is
        // recomputed every frame (cheap) instead of living in the layout cache.
        let footer_commands = self.footer_commands();
        let hints_height = calculate_footer_height(terminal_width, &footer_commands);
        // A status / confirmation message replaces the hints and may wrap:
        // give it the rows it needs (capped, so the view keeps its space).
        let message_height = crate::tui::views::footer_message_line(
            self.ui_state.show_help,
            self.confirmation_message().as_deref(),
            &self.ui_state.status_message,
            &self.theme,
        )
        .filter(|_| !self.ui_state.command_mode && !self.view_state.filter_mode)
        .map(|line| {
            const MAX_MESSAGE_ROWS: u16 = 4;
            crate::tui::views::text::wrapped_height(&[line], terminal_width.saturating_sub(2))
                .min(MAX_MESSAGE_ROWS)
                + 2
        })
        .unwrap_or(0);
        self.ui_state.cached_footer_height = hints_height.max(message_height);

        let header_height = self.ui_state.cached_header_height;
        let footer_constraint = self.ui_state.cached_footer_height;

        // Ensure we have minimum terminal size
        use crate::tui::constants::MIN_TERMINAL_WIDTH;
        let min_height = header_height + footer_constraint + 3; // header + footer + min content
        let min_width = MIN_TERMINAL_WIDTH;

        if terminal_height < min_height || terminal_width < min_width {
            // Terminal too small - show error
            let error_msg = format!(
                "Terminal too small! Need at least {}x{} (current: {}x{})",
                min_width, min_height, terminal_width, terminal_height
            );
            let error_lines = vec![
                Line::from(""),
                Line::from(error_msg),
                Line::from("Please resize your terminal window."),
            ];
            let error_block = Block::default().title("Error").borders(Borders::ALL);
            let error_para = Paragraph::new(error_lines).block(error_block);
            f.render_widget(error_para, f.area());
            return;
        }

        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                if self.config.ui.headless {
                    Constraint::Length(0) // No header in headless mode
                } else {
                    Constraint::Length(header_height) // Cached header height
                },
                Constraint::Min(0),                    // Main content (flexible)
                Constraint::Length(footer_constraint), // Cached footer height
            ])
            .split(f.area());

        let resources = self.get_filtered_resources();
        // Only render header if not in headless mode
        if !self.config.ui.headless {
            let health_percentage = self.calculate_health_percentage();
            let health_filter_status = match self.view_state.health_filter {
                HealthFilter::Healthy => Some("healthy"),
                HealthFilter::Unhealthy => Some("unhealthy"),
                HealthFilter::Suspended => Some("suspended"),
                HealthFilter::All => None,
            };

            let browsing = self.browsing_label();
            render_header(
                f,
                chunks[0],
                HeaderProps {
                    state: &self.state,
                    controller_pods: &self.controller_pods,
                    context: &self.context,
                    namespace: &self.namespace,
                    filter: self.flux_filter(),
                    kind_filter: &self.view_state.kind_filter,
                    filtered_count: resources.len(),
                    health_percentage,
                    health_filter: health_filter_status,
                    read_only: self.config.read_only,
                    no_icons: self.config.ui.no_icons,
                    browsing: browsing.as_deref(),
                    syncing: self.sync_progress(),
                },
                &self.theme,
            );
        }
        self.render_main(f, chunks[1]);
        let confirmation_message = self.confirmation_message();
        render_footer(
            f,
            chunks[2],
            FooterProps {
                command_mode: self.ui_state.command_mode,
                command_buffer: &self.ui_state.command_buffer,
                filter_mode: self.view_state.filter_mode,
                filter: &self.view_state.filter,
                search_input_mode: self.view_state.text_search.input_mode,
                search_query: &self.view_state.text_search.query,
                show_help: self.ui_state.show_help,
                show_quit_confirm: self.ui_state.show_quit_confirm,
                confirmation_message: confirmation_message.as_deref(),
                status_message: &self.ui_state.status_message,
                nav_commands: &footer_commands,
            },
            &self.theme,
        );
    }

    /// Calculate health percentage based on filtered resources
    /// This calculates health for resources matching the current name/resource type filters,
    /// but before applying the health filter itself.
    pub(crate) fn calculate_health_percentage(&self) -> f64 {
        let mut filtered_resources = self.kind_filtered_resources();

        // Apply namespace filter if set
        if let Some(namespace) = self.namespace() {
            filtered_resources.retain(|r| r.namespace == *namespace);
        }

        if !self.view_state.filter.is_empty() {
            if let Some(label_filter) = self.view_state.filter.strip_prefix("label:") {
                if label_filter.is_empty() {
                    filtered_resources.retain(|r| !r.labels.is_empty());
                } else if let Some((key, value)) = label_filter.split_once('=') {
                    filtered_resources.retain(|r| {
                        r.labels
                            .iter()
                            .any(|(k, v)| k.starts_with(key) && v.starts_with(value))
                    });
                } else {
                    filtered_resources
                        .retain(|r| r.labels.keys().any(|k| k.starts_with(label_filter)));
                }
            } else if let Some(ann_filter) = self
                .view_state
                .filter
                .strip_prefix("ann:")
                .or_else(|| self.view_state.filter.strip_prefix("annotations:"))
            {
                if ann_filter.is_empty() {
                    filtered_resources.retain(|r| !r.annotations.is_empty());
                } else if let Some((key, value)) = ann_filter.split_once('=') {
                    filtered_resources.retain(|r| {
                        r.annotations
                            .iter()
                            .any(|(k, v)| k.starts_with(key) && v.starts_with(value))
                    });
                } else {
                    filtered_resources
                        .retain(|r| r.annotations.keys().any(|k| k.starts_with(ann_filter)));
                }
            } else {
                filtered_resources.retain(|r| r.name.contains(&self.view_state.filter));
            }
        }

        if filtered_resources.is_empty() {
            return 100.0; // No resources = 100% healthy (nothing to be unhealthy)
        }

        let healthy_count = filtered_resources
            .iter()
            .filter(|r| {
                let is_ready = r.ready.unwrap_or(true); // null status treated as healthy
                let is_suspended = r.suspended.unwrap_or(false);
                is_ready && !is_suspended
            })
            .count();

        (healthy_count as f64 / filtered_resources.len() as f64) * 100.0
    }

    fn render_main(&mut self, f: &mut Frame, area: Rect) {
        // Cache page size for PageUp/PageDown: visible rows = area height minus top/bottom borders
        self.view_state.page_size = (area.height as usize).saturating_sub(2).max(1);

        if self.has_connection_error() {
            self.render_connection_error_screen(f, area);
            // If help, submenu, or quit confirm is active, render it on top!
            if self.ui_state.show_help {
                render_help(
                    f,
                    area,
                    &self.theme,
                    &self.namespace_hotkeys.clone(),
                    &self.view_help(),
                    &mut self.ui_state.help_scroll,
                );
            } else if let Some(ref mut submenu) = self.view_state.submenu_state {
                render_submenu(f, area, submenu, &self.theme);
            }
            if self.ui_state.show_quit_confirm {
                render_quit_confirm(f, area, &self.theme);
            }
            return;
        }

        if let Some(message) = self.confirmation_message() {
            render_confirmation(f, area, &message, &self.theme);
            return;
        }

        if self.ui_state.show_help {
            render_help(
                f,
                area,
                &self.theme,
                &self.namespace_hotkeys.clone(),
                &self.view_help(),
                &mut self.ui_state.help_scroll,
            );
        } else {
            match self.view_state.current_view {
                View::ResourceList => {
                    let resources = self.get_filtered_resources();
                    let access_notice = self.access_notice();
                    let mixed_notice = self.mixed_notice();
                    render_resource_list(
                        f,
                        area,
                        ResourceListProps {
                            resources: &resources,
                            kind_filter: &self.view_state.kind_filter,
                            resource_objects: &self.resource_objects,
                            no_icons: self.config.ui.no_icons,
                            favorites: &self.selection_state.favorites,
                            sort_field: self.view_state.sort_field,
                            sort_reverse: self.view_state.sort_reverse,
                            access_notice: access_notice.as_deref(),
                            notice: mixed_notice.as_deref(),
                            syncing: self.sync_progress(),
                        },
                        ListCursor::new(
                            self.view_state.selected_index,
                            &mut self.view_state.scroll_offset,
                        )
                        .with_widths(&mut self.view_state.column_widths),
                        &self.theme,
                    );
                }
                View::ResourceDetail => {
                    render_resource_detail(
                        f,
                        area,
                        &self.selection_state.selected_resource_key,
                        &self.state,
                        &self.resource_objects,
                        &self.theme,
                    );
                }
                View::ResourceDescribe => {
                    render_resource_describe(
                        f,
                        area,
                        Watched {
                            key: &self.selection_state.selected_resource_key,
                            state: &self.state,
                            objects: &self.resource_objects,
                        },
                        Fetched::new(
                            self.async_state.describe.result(),
                            self.async_state.describe.is_loading(),
                        ),
                        self.describe_manager_pending(),
                        TextScroll::new(
                            &mut self.view_state.describe_scroll_offset,
                            &mut self.view_state.text_search,
                        ),
                        &self.theme,
                    );
                }
                View::ResourceYAML => {
                    render_resource_yaml(
                        f,
                        area,
                        Watched {
                            key: &self.selection_state.selected_resource_key,
                            state: &self.state,
                            objects: &self.resource_objects,
                        },
                        Fetched::new(
                            self.async_state.yaml.result(),
                            self.async_state.yaml.is_loading(),
                        ),
                        TextScroll::new(
                            &mut self.view_state.yaml_scroll_offset,
                            &mut self.view_state.text_search,
                        ),
                        &self.theme,
                    );
                }
                View::KindList => {
                    // Rows borrow `self`; the scroll offset is written back after.
                    let mut scroll_offset = self.view_state.scroll_offset;
                    let mut widths = std::mem::take(&mut self.view_state.column_widths);
                    let rows = self.filtered_kind_rows();
                    let request = self.async_state.kind_list.key();
                    views::render_kind_list(
                        f,
                        area,
                        KindListProps {
                            spec: request.map(|r| &r.spec),
                            namespace: &request.and_then(|r| r.namespace.clone()),
                            snapshot: self.async_state.kind_list.result(),
                            rows: &rows,
                            error: self.view_state.kind_list_error.as_deref(),
                            loading: self.async_state.kind_list.is_loading(),
                        },
                        ListCursor::new(self.view_state.selected_index, &mut scroll_offset)
                            .with_widths(&mut widths),
                        &self.theme,
                    );
                    self.view_state.scroll_offset = scroll_offset;
                    self.view_state.column_widths = widths;
                }
                View::OwnershipList => {
                    // Rows borrow `self`; the scroll offset is written back after.
                    let mut scroll_offset = self.view_state.scroll_offset;
                    let mut widths = std::mem::take(&mut self.view_state.column_widths);
                    let rows = self.filtered_sweep_rows();
                    views::render_ownership_list(
                        f,
                        area,
                        OwnershipListProps {
                            request: self.view_state.sweep_request.as_ref(),
                            result: self.async_state.sweep.result(),
                            show: self.view_state.sweep_show,
                            namespace: self.view_state.sweep_namespace.as_deref(),
                            rows: &rows,
                            loading: self.async_state.sweep.is_loading(),
                            progress: self.async_state.sweep.progress(),
                            filter: &self.view_state.filter,
                        },
                        ListCursor::new(self.view_state.selected_index, &mut scroll_offset)
                            .with_widths(&mut widths),
                        &self.theme,
                    );
                    self.view_state.scroll_offset = scroll_offset;
                    self.view_state.column_widths = widths;
                }
                View::HelmValues => {
                    views::render_helm_values(
                        f,
                        area,
                        &self.selection_state.selected_resource_key,
                        Fetched::new(
                            self.async_state.helm_values.result(),
                            self.async_state.helm_values.is_loading(),
                        ),
                        TextScroll::new(
                            &mut self.view_state.helm_values_scroll_offset,
                            &mut self.view_state.text_search,
                        ),
                        &self.theme,
                    );
                }
                View::ResourceTrace => {
                    views::trace::render_resource_trace(
                        f,
                        area,
                        Fetched::new(
                            self.async_state
                                .trace
                                .result()
                                .and_then(super::state::TraceResponse::traced),
                            self.async_state.trace.is_loading(),
                        ),
                        TextScroll::new(
                            &mut self.view_state.trace_scroll_offset,
                            &mut self.view_state.text_search,
                        ),
                        &self.theme,
                    );
                }
                View::ResourceFavorites => {
                    let resources = self.get_filtered_resources();
                    render_resource_list(
                        f,
                        area,
                        ResourceListProps {
                            resources: &resources,
                            kind_filter: &self.view_state.kind_filter,
                            resource_objects: &self.resource_objects,
                            no_icons: self.config.ui.no_icons,
                            favorites: &self.selection_state.favorites,
                            sort_field: self.view_state.sort_field,
                            sort_reverse: self.view_state.sort_reverse,
                            // Favorites is curated; an empty list there isn't
                            // an RBAC signal, so keep the neutral empty-state.
                            access_notice: None,
                            notice: None,
                            syncing: None,
                        },
                        ListCursor::new(
                            self.view_state.selected_index,
                            &mut self.view_state.scroll_offset,
                        )
                        .with_widths(&mut self.view_state.column_widths),
                        &self.theme,
                    );
                }
                View::ResourceGraph => {
                    views::render_resource_graph(
                        f,
                        area,
                        Fetched::new(
                            self.async_state.graph.result().map(|r| &r.graph),
                            self.async_state.graph.is_loading(),
                        ),
                        &mut self.view_state.graph_scroll_offset,
                        self.view_state.graph_focus_index,
                        self.view_state.graph_highlight.as_ref(),
                        &self.theme,
                    );
                }
                View::ResourceHistory => {
                    if let Some(key) = &self.selection_state.selected_resource_key {
                        if let Some(resource) = self.state.get(key) {
                            if render_reconciliation_history(
                                f,
                                area,
                                &resource,
                                &self.resource_objects,
                                &mut self.view_state.history_scroll_offset,
                                &self.theme,
                            )
                            .is_err()
                            {
                                // Error already rendered in the function
                            }
                        } else {
                            let text = vec![
                                ratatui::text::Line::from("Resource not found"),
                                ratatui::text::Line::from(""),
                                ratatui::text::Line::from("Press Esc to go back"),
                            ];
                            let paragraph = Paragraph::new(text)
                                .style(Style::default().fg(self.theme.text_secondary));
                            f.render_widget(paragraph, area);
                        }
                    } else {
                        let text = vec![
                            ratatui::text::Line::from("No resource selected"),
                            ratatui::text::Line::from(""),
                            ratatui::text::Line::from(
                                "Select a resource and press 'h' to view history",
                            ),
                        ];
                        let paragraph = Paragraph::new(text)
                            .style(Style::default().fg(self.theme.text_secondary));
                        f.render_widget(paragraph, area);
                    }
                }
                View::Logs => {
                    views::render_controller_logs(
                        f,
                        area,
                        Fetched::new(self.logs.session.as_ref(), self.logs.is_loading()),
                        self.logs.follow,
                        TextScroll::new(
                            &mut self.view_state.log_scroll_offset,
                            &mut self.view_state.text_search,
                        ),
                        &self.theme,
                    );
                }
                View::EventList => {
                    let events = self.filtered_kube_events();
                    views::render_kube_events(
                        f,
                        area,
                        EventListProps {
                            events: &events,
                            total_count: self.kube_events.len(),
                            filter: &self.view_state.filter,
                            all_namespaces: self.namespace.is_none(),
                        },
                        ListCursor::new(
                            self.view_state.selected_index,
                            &mut self.view_state.scroll_offset,
                        ),
                        &self.theme,
                    );
                }
                View::WorkloadList => {
                    views::render_workload_list(
                        f,
                        area,
                        &self.view_state.workload_rows,
                        self.async_state
                            .inventory_status
                            .result()
                            .map(Vec::as_slice),
                        self.view_state.selected_index,
                        &mut self.view_state.scroll_offset,
                        &self.theme,
                    );
                }
                View::AppTree => {
                    // Rows borrow `self`; the scroll offset is written back after.
                    let mut scroll_offset = self.view_state.scroll_offset;
                    let mut widths = std::mem::take(&mut self.view_state.column_widths);
                    let rows = self.filtered_app_rows();
                    views::render_app_tree(
                        f,
                        area,
                        views::AppTreeProps {
                            title: &self.view_state.app_title,
                            snapshot: Fetched::new(
                                self.async_state.app.result(),
                                self.async_state.app.is_loading(),
                            ),
                            rows: &rows,
                            filter: &self.view_state.filter,
                        },
                        ListCursor::new(self.view_state.selected_index, &mut scroll_offset)
                            .with_widths(&mut widths),
                        &self.theme,
                    );
                    self.view_state.scroll_offset = scroll_offset;
                    self.view_state.column_widths = widths;
                }
                View::InventoryList => {
                    views::render_inventory_list(
                        f,
                        area,
                        &self.view_state.inventory_rows,
                        Fetched::new(
                            self.async_state
                                .inventory_status
                                .result()
                                .map(Vec::as_slice),
                            self.async_state.inventory_status.is_loading(),
                        ),
                        ListCursor::new(
                            self.view_state.selected_index,
                            &mut self.view_state.scroll_offset,
                        )
                        .with_widths(&mut self.view_state.column_widths),
                        &self.theme,
                    );
                }
                View::WorkloadDetail => {
                    views::render_workload_detail(
                        f,
                        area,
                        Fetched::new(
                            self.async_state.workload.result(),
                            self.async_state.workload.is_loading(),
                        ),
                        self.async_state.workload_metrics.result(),
                        TextScroll::new(
                            &mut self.view_state.workload_scroll_offset,
                            &mut self.view_state.text_search,
                        ),
                        &self.theme,
                    );
                }
                View::Pulse => {
                    let resources = self.pulse_resources();
                    // Cloned so the &self method borrow ends before the
                    // &mut view_state borrows below.
                    let flux_report = self.flux_report_object().cloned();
                    views::render_pulse(
                        f,
                        area,
                        PulseProps {
                            resources: &resources,
                            flux_report: flux_report.as_ref(),
                            controller_pods: &self.controller_pods.get_all_pods(),
                            namespace: self.namespace.as_deref(),
                        },
                        TextScroll::new(
                            &mut self.view_state.pulse_scroll_offset,
                            &mut self.view_state.text_search,
                        ),
                        &self.theme,
                    );
                }
                View::ResourceEdit => {
                    let msg = if self.async_state.edit_save_result_rx.is_some() {
                        "Saving changes..."
                    } else if self.async_state.edit_editor_launched {
                        "Editing in external editor..."
                    } else {
                        "Loading resource..."
                    };
                    let paragraph = Paragraph::new(msg)
                        .alignment(ratatui::layout::Alignment::Center)
                        .block(Block::default().borders(Borders::ALL).title("Edit"));
                    f.render_widget(paragraph, area);
                }
                View::Help => {
                    render_help(
                        f,
                        area,
                        &self.theme,
                        &self.namespace_hotkeys.clone(),
                        &self.view_help(),
                        &mut self.ui_state.help_scroll,
                    );
                }
            }

            // Submenu popup overlays whatever view is active. Takes `&mut`
            // so the scroll can be reconciled with the popup's real height.
            if let Some(ref mut submenu) = self.view_state.submenu_state {
                render_submenu(f, area, submenu, &self.theme);
            }
        }

        // Watch-degraded banner: overlaid on the content's top border (no layout
        // shift) so the user knows displayed data may be stale while reconnecting.
        self.render_watch_degraded_banner(f, area);

        // Quit confirm renders as a popup overlay on top of the current view,
        // so it must come last — after the background view has been drawn.
        if self.ui_state.show_quit_confirm {
            render_quit_confirm(f, area, &self.theme);
        }
    }

    /// Render the "watch degraded" warning banner in the top-right corner of
    /// the content area while one or more watchers are erroring/reconnecting.
    fn render_watch_degraded_banner(&self, f: &mut Frame, area: Rect) {
        if !self.is_watch_degraded() || self.has_connection_error() {
            return;
        }

        let icon = if self.config.ui.no_icons { "!" } else { "⚠" };
        let msg = format!(
            " {} Watch degraded ({}) — data may be stale, reconnecting... ",
            icon,
            self.degraded_watcher_count()
        );
        let width = msg.chars().count() as u16;
        if area.width <= width + 2 || area.height == 0 {
            return;
        }

        let banner_area = Rect {
            x: area.x + area.width - width - 2,
            y: area.y,
            width,
            height: 1,
        };
        let banner = Paragraph::new(Line::from(ratatui::text::Span::styled(
            msg,
            Style::default()
                .fg(self.theme.status_error)
                .add_modifier(ratatui::style::Modifier::BOLD),
        )));
        f.render_widget(banner, banner_area);
    }
}
