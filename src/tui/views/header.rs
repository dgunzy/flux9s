//! Header view rendering

use crate::tui::app::state::ControllerPodState;
use crate::tui::theme::Theme;
use crate::watcher::ResourceState;
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};
use std::collections::HashMap;

/// What the header shows. `browsing` is set while browsing a non-Flux kind (#267): it replaces the
/// Flux resource summary, keeping the Flux total as the anchor.
pub struct HeaderProps<'a> {
    pub state: &'a ResourceState,
    pub controller_pods: &'a ControllerPodState,
    pub context: &'a str,
    pub namespace: &'a Option<String>,
    pub filter: &'a str,
    pub kind_filter: &'a crate::models::kind_filter::KindFilter,
    pub filtered_count: usize,
    pub health_percentage: f64,
    pub health_filter: Option<&'a str>,
    pub read_only: bool,
    pub no_icons: bool,
    pub browsing: Option<&'a str>,
    /// `(settled, total)` Flux kinds while the watchers are still filling
    /// the list in (`App::sync_progress`).
    pub syncing: Option<(usize, usize)>,
}

/// Render the main header with context, namespace, totals, and resource counts
pub fn render_header(f: &mut Frame, area: Rect, props: HeaderProps<'_>, theme: &Theme) {
    let HeaderProps {
        state,
        controller_pods,
        context,
        namespace,
        filter,
        kind_filter,
        filtered_count,
        health_percentage,
        health_filter,
        read_only,
        no_icons,
        browsing,
        syncing,
    } = props;
    // Split header into left (info), middle (controller status), and right (ASCII art)
    let header_chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage(60), // Left: context/namespace/resources
            Constraint::Percentage(15), // Middle: controller status
            Constraint::Percentage(25), // Right: ASCII logo
        ])
        .split(area);

    let left_area = header_chunks[0];
    let middle_area = header_chunks[1];
    let right_area = header_chunks[2];

    let counts = state.count_by_type();
    let total: usize = counts.values().sum();

    // Sort resource types alphabetically for stable display
    let mut type_counts: Vec<_> = counts.iter().collect();
    type_counts.sort_by_key(|(resource_type, _)| *resource_type);

    // Create multi-line header similar to k9s
    let namespace_display = namespace.as_ref().map(|ns| ns.as_str()).unwrap_or("all");

    // Build filter status - show what's being filtered and how to clear
    let mut filter_parts = Vec::new();

    if !filter.is_empty() {
        filter_parts.push(format!("name='{}'", filter));
    }

    match kind_filter.view() {
        Some(view) => filter_parts.push(format!("view={view}")),
        None if !kind_filter.is_all() => filter_parts.push(format!(
            "type={}",
            kind_filter.all_labels().collect::<Vec<_>>().join(",")
        )),
        None => {}
    }

    if let Some(health_filter) = health_filter {
        filter_parts.push(format!("health={}", health_filter));
    }

    // Calculate available width for resource types (accounting for "Resources: " prefix and borders)
    let available_width = left_area.width.saturating_sub(12); // "Resources: " = 11 chars + 1 padding

    // When filtering by type, show only that type's count; otherwise show all types
    let type_summary_parts: Vec<String> = if let Some(resource_type) = kind_filter.single() {
        // Show only the filtered resource type with its filtered count
        vec![format!("{}:{}", resource_type, filtered_count)]
    } else if !kind_filter.is_all() {
        // Several kinds: each selected kind with its count, in the order given
        kind_filter
            .kinds()
            .iter()
            .map(|kind| format!("{}:{}", kind, counts.get(kind).copied().unwrap_or(0)))
            // Mixed-in Kubernetes kinds (#304) aren't in the Flux counts.
            .chain(
                kind_filter
                    .native_kinds()
                    .iter()
                    .map(|k| k.label().to_string()),
            )
            .collect()
    } else {
        // Show all resource types with their counts
        type_counts
            .iter()
            .map(|(resource_type, count)| format!("{}:{}", resource_type, count))
            .collect()
    };

    // Wrap resource types into lines
    // Show "Resources:" only on the first line, then wrap the list
    let mut resource_lines = Vec::new();
    let mut current_line = String::new();
    let mut is_first_line = true;

    for part in &type_summary_parts {
        let part_with_space = format!("{} ", part);
        let prefix = if is_first_line {
            "Resources: "
        } else {
            // Indent continuation lines to align with content
            "           " // Same width as "Resources: "
        };

        if current_line.len() + part_with_space.len() > available_width as usize
            && !current_line.is_empty()
        {
            // Start new line
            resource_lines.push(Line::from(vec![
                Span::styled(prefix, Style::default().fg(theme.header_resources)),
                Span::raw(current_line.clone()),
            ]));
            current_line = part_with_space;
            is_first_line = false;
        } else {
            if current_line.is_empty() && is_first_line {
                // First line - don't add prefix yet, will add when flushing
            }
            current_line.push_str(&part_with_space);
        }
    }
    // Add the last line
    if !current_line.is_empty() {
        let prefix = if is_first_line {
            "Resources: "
        } else {
            "           "
        };
        resource_lines.push(Line::from(vec![
            Span::styled(prefix, Style::default().fg(theme.header_resources)),
            Span::raw(current_line),
        ]));
    }

    // Build header lines with clean structure
    let mut context_line_spans = vec![
        Span::styled("Context: ", Style::default().fg(theme.header_resources)),
        Span::styled(context, theme.header_context_style()),
        Span::raw("  "),
        Span::styled("Namespace: ", Style::default().fg(theme.header_resources)),
        Span::styled(
            namespace_display,
            theme.header_namespace_style(namespace_display == "all"),
        ),
    ];

    // Add health percentage indicator
    let health_color = if health_percentage >= 90.0 {
        theme.status_ready
    } else if health_percentage >= 70.0 {
        theme.status_unknown // Yellow for warning state
    } else {
        theme.status_error
    };
    let health_icon = if no_icons {
        "[HEALTH]"
    } else if health_percentage >= 90.0 {
        "●"
    } else if health_percentage >= 70.0 {
        "⚠"
    } else {
        "✗"
    };
    context_line_spans.push(Span::raw("  "));
    context_line_spans.push(Span::styled(
        format!("{} {:.1}%", health_icon, health_percentage),
        Style::default()
            .fg(health_color)
            .add_modifier(Modifier::BOLD),
    ));

    // Add readonly indicator if enabled
    if read_only {
        context_line_spans.push(Span::raw("  "));
        let readonly_text = if no_icons {
            "[READONLY]"
        } else {
            "🔒 READONLY"
        };
        context_line_spans.push(Span::styled(
            readonly_text,
            Style::default()
                .fg(theme.status_error)
                .add_modifier(Modifier::BOLD),
        ));
    }

    let mut header_lines = vec![Line::from(context_line_spans)];

    if let Some(browsing) = browsing {
        header_lines.push(Line::from(vec![
            Span::styled("Browsing: ", Style::default().fg(theme.header_resources)),
            Span::styled(
                browsing.to_string(),
                Style::default()
                    .fg(theme.header_total)
                    .add_modifier(Modifier::BOLD),
            ),
        ]));
        header_lines.push(Line::from(vec![
            Span::styled("Flux: ", Style::default().fg(theme.header_resources)),
            Span::raw(format!("{total} resources  ")),
            Span::styled(":flux to return", Style::default().fg(theme.text_secondary)),
        ]));
        while header_lines.len() < 5 {
            header_lines.push(Line::from(""));
        }
        let header = Paragraph::new(header_lines).block(Block::default().borders(Borders::ALL));
        f.render_widget(header, left_area);
        render_controller_status(f, middle_area, controller_pods, theme, no_icons);
        render_header_ascii(f, right_area, controller_pods, theme);
        return;
    }

    // Add filter status line if filtering is active - make it prominent and informative
    if !filter_parts.is_empty() {
        let filter_display = filter_parts.join(" + ");
        let clear_hint = if !filter.is_empty() {
            "Clear: /"
        } else if !kind_filter.is_all() || health_filter.is_some() {
            "Clear: :all"
        } else {
            ""
        };

        let filter_icon = if no_icons { "[FILTER]" } else { "⚠ Filter: " };
        header_lines.push(Line::from(vec![
            Span::styled(
                filter_icon,
                Style::default()
                    .fg(theme.header_filter)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                filter_display.clone(),
                Style::default().fg(theme.header_filter),
            ),
            Span::raw("  |  "),
            Span::styled(
                format!("Showing {} of {}", filtered_count, total),
                Style::default().fg(theme.header_filter),
            ),
            Span::raw("  |  "),
            Span::styled(clear_hint, Style::default().fg(theme.text_secondary)),
        ]));
    }

    // Add Flux9s and Total line - always show total, and filtered count when filtering
    let total_display = if !filter_parts.is_empty() {
        format!("{} (filtered: {})", total, filtered_count)
    } else {
        format!("{}", total)
    };

    let mut total_line = vec![
        Span::styled(
            "Total Resources: ",
            Style::default().fg(theme.header_resources),
        ),
        Span::styled(
            &total_display,
            Style::default()
                .fg(theme.header_total)
                .add_modifier(Modifier::BOLD),
        ),
    ];
    // The total is still growing while watchers deliver their first lists.
    if let Some((settled, kinds)) = syncing {
        total_line.push(Span::styled(
            format!("  syncing {settled}/{kinds} kinds…"),
            Style::default().fg(theme.text_secondary),
        ));
    }
    header_lines.push(Line::from(total_line));

    // Add resource type lines
    header_lines.extend(resource_lines);

    // Ensure we have at least 5 content lines to match ASCII art height
    // This prevents ratatui from adding extra blank lines at the bottom
    while header_lines.len() < 5 {
        header_lines.push(Line::from(""));
    }

    let header = Paragraph::new(header_lines).block(Block::default().borders(Borders::ALL));
    f.render_widget(header, left_area);

    // Render controller status in the middle
    render_controller_status(f, middle_area, controller_pods, theme, no_icons);

    // Render ASCII art on the right
    render_header_ascii(f, right_area, controller_pods, theme);
}

/// Render the ASCII art logo
pub fn render_header_ascii(
    f: &mut Frame,
    area: Rect,
    controller_pods: &ControllerPodState,
    theme: &Theme,
) {
    // Simple ASCII art - one line per character row
    let ascii_lines = [
        " _____ _             ___      ",
        "|  ___| |_   ___  __/ _ \\ ___ ",
        "| |_  | | | | \\ \\/ / (_) / __|",
        "|  _| | | |_| |>  < \\__, \\__ \\",
        "|_|   |_|\\__,_/_/\\_\\  /_/|___/",
    ];

    let mut lines: Vec<Line> = ascii_lines
        .iter()
        .map(|line| {
            Line::from(vec![Span::styled(
                *line,
                Style::default()
                    .fg(theme.header_ascii)
                    .add_modifier(Modifier::BOLD),
            )])
        })
        .collect();

    // Add Flux version if available
    if let Some(version) = controller_pods.get_flux_version() {
        lines.push(Line::from("")); // Empty line for spacing
        lines.push(Line::from(vec![Span::styled(
            format!("Flux {}", version),
            Style::default().fg(theme.header_ascii),
        )]));
    }

    // Center the ASCII art vertically and horizontally
    let paragraph = Paragraph::new(lines).alignment(ratatui::layout::Alignment::Center);
    f.render_widget(paragraph, area);
}

/// Render controller pod status in the middle header column
fn render_controller_status(
    f: &mut Frame,
    area: Rect,
    controller_pods: &ControllerPodState,
    theme: &Theme,
    no_icons: bool,
) {
    use crate::tui::app::state::ControllerPodInfo;

    let all_pods = controller_pods.get_all_pods();

    if all_pods.is_empty() {
        // No controllers found - show message
        let block = Block::default()
            .borders(Borders::ALL)
            .title("Controllers")
            .style(Style::default().fg(theme.header_resources));
        let text = Paragraph::new("N/A")
            .block(block)
            .style(Style::default().fg(theme.status_unknown));
        f.render_widget(text, area);
        return;
    }

    // Group pods by controller type
    let mut controller_groups: HashMap<&str, Vec<&ControllerPodInfo>> = HashMap::new();
    for pod in &all_pods {
        if let Some(controller_name) = extract_controller_name(&pod.name) {
            controller_groups
                .entry(controller_name)
                .or_default()
                .push(pod);
        }
    }

    let mut lines = Vec::new();
    let status_letters = [' ', 'S', 'T', 'A', 'T', 'U', 'S', ' '];
    let mut line_index = 0;

    for controller_name in crate::tui::constants::FLUX_CONTROLLER_NAMES {
        if let Some(pods) = controller_groups.get(controller_name) {
            let short_name = abbreviate_controller_name(controller_name);

            let total_replicas = pods.len();
            let ready_replicas = pods.iter().filter(|p| p.ready).count();
            let all_ready = ready_replicas == total_replicas;

            let (status_icon, status_color) = if all_ready {
                (if no_icons { "[OK]" } else { "✓" }, theme.status_ready)
            } else if ready_replicas > 0 {
                (if no_icons { "[WARN]" } else { "⚠" }, theme.status_unknown)
            } else {
                (if no_icons { "[ERR]" } else { "✗" }, theme.status_error)
            };

            let version = pods
                .iter()
                .find_map(|p| p.version.as_ref())
                .map(|v| v.as_str())
                .unwrap_or("?");

            let status_char = status_letters.get(line_index).unwrap_or(&' ');
            let line_spans = vec![
                Span::styled(
                    format!(" {}  ", status_char),
                    Style::default()
                        .fg(theme.header_resources)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("{:<5} ", short_name),
                    Style::default().fg(theme.header_resources),
                ),
                Span::styled(
                    format!("{}/{} ", ready_replicas, total_replicas),
                    Style::default().fg(theme.header_total),
                ),
                Span::styled(
                    format!("{} ", status_icon),
                    Style::default()
                        .fg(status_color)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(version, Style::default().fg(theme.header_context)),
            ];
            lines.push(Line::from(line_spans));
            line_index += 1;
        }
    }

    let paragraph = Paragraph::new(lines);
    f.render_widget(paragraph, area);
}

/// Match pod name prefix against known Flux controllers
fn extract_controller_name(pod_name: &str) -> Option<&str> {
    crate::tui::constants::FLUX_CONTROLLER_NAMES
        .iter()
        .find(|&&controller| pod_name.starts_with(controller))
        .copied()
}

/// Abbreviate controller names for compact display
fn abbreviate_controller_name(name: &str) -> &str {
    match name {
        "source-controller" => "Src",
        "kustomize-controller" => "Kstz",
        "helm-controller" => "Helm",
        "notification-controller" => "Notif",
        "image-reflector-controller" => "ImgR",
        "image-automation-controller" => "ImgA",
        "source-watcher" => "SrcW",
        "flux-operator" => "Oper",
        _ => "?",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    fn render(browsing: Option<&str>) -> String {
        render_with(browsing, &crate::models::kind_filter::KindFilter::all())
    }

    fn render_with(
        browsing: Option<&str>,
        kind_filter: &crate::models::kind_filter::KindFilter,
    ) -> String {
        render_syncing(browsing, kind_filter, None)
    }

    fn render_syncing(
        browsing: Option<&str>,
        kind_filter: &crate::models::kind_filter::KindFilter,
        syncing: Option<(usize, usize)>,
    ) -> String {
        let mut terminal = Terminal::new(TestBackend::new(160, 8)).unwrap();
        terminal
            .draw(|f| {
                render_header(
                    f,
                    f.area(),
                    HeaderProps {
                        state: &ResourceState::default(),
                        controller_pods: &ControllerPodState::default(),
                        context: "ctx",
                        namespace: &Some("apps".to_string()),
                        filter: "",
                        kind_filter,
                        filtered_count: 0,
                        health_percentage: 100.0,
                        health_filter: None,
                        read_only: false,
                        no_icons: false,
                        browsing,
                        syncing,
                    },
                    &Theme::default(),
                )
            })
            .unwrap();
        terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect()
    }

    #[test]
    fn browsing_replaces_the_flux_summary_but_keeps_the_way_home() {
        let out = render(Some("Cluster › deployments (27)"));
        assert!(out.contains("Browsing: Cluster › deployments (27)"));
        assert!(out.contains(":flux to return"));
        assert!(out.contains("Namespace: apps"), "context line unchanged");
        assert!(!out.contains("Total Resources"));
    }

    #[test]
    fn a_kind_set_or_view_shows_in_the_filter_line() {
        use crate::models::kind_filter::KindFilter;
        let kinds = KindFilter::parse("ks,hr").unwrap();
        let out = render_with(None, &kinds);
        assert!(out.contains("type=Kustomization,HelmRelease"), "{out}");
        assert!(out.contains("Kustomization:0") && out.contains("HelmRelease:0"));
        assert!(out.contains("Clear: :all"));

        let view = render_with(None, &kinds.named("apps"));
        assert!(view.contains("view=apps"), "{view}");
    }

    #[test]
    fn flux_mode_header_is_unchanged() {
        let out = render(None);
        assert!(out.contains("Total Resources"));
        assert!(!out.contains("Browsing:"));
        assert!(!out.contains("syncing"), "nothing to say once synced");
    }

    #[test]
    fn the_total_says_it_is_still_growing_while_kinds_sync() {
        let all = crate::models::kind_filter::KindFilter::all();
        let out = render_syncing(None, &all, Some((7, 18)));
        assert!(out.contains("syncing 7/18 kinds…"), "{out}");
    }
}
