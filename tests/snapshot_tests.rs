//! Snapshot tests for TUI rendering
//!
//! These tests use insta to capture and compare the rendered output of the TUI views.
//! Run `cargo insta review` to review and accept snapshot changes.

use flux9s::config::{Config, UiConfig};
use flux9s::tui::Theme;
use flux9s::tui::app::state::{ControllerPodState, SortField, TextSearchState};
use flux9s::tui::views::props::{Fetched, ListCursor, TextScroll, Watched};
use flux9s::tui::views::{
    FooterProps, HeaderProps, ResourceListProps, render_footer, render_header,
    render_resource_describe, render_resource_detail, render_resource_list, render_resource_yaml,
};
use flux9s::watcher::{ResourceInfo, ResourceState};
use insta::assert_snapshot;
use ratatui::{Terminal, backend::TestBackend};
use std::collections::{HashMap, HashSet};

/// Create a test theme
fn create_test_theme() -> Theme {
    Theme::default()
}

/// Create a test config
fn create_test_config() -> Config {
    Config {
        read_only: false,
        default_namespace: "".to_string(),
        default_controller_namespace: "".to_string(),
        discover_flux_resources: false,
        native_resources: true,
        metrics_source: flux9s::kube::metrics::MetricsSourceSetting::Auto,
        namespace_hotkeys: vec![],
        ui: UiConfig {
            enable_mouse: false,
            headless: false,
            no_icons: false,
            skin: "default".to_string(),
            skin_read_only: None,
            splashless: true, // Skip splash for tests
            rbac_warnings: true,
        },
        context_skins: HashMap::new(),
        cluster: HashMap::new(),
        favorites: vec![],
        default_resource_filter: None,
        views: Default::default(),
        ownership: Default::default(),
        default_sort: None,
        connect_timeout_seconds: flux9s::kube::health::DEFAULT_CONNECT_TIMEOUT_SECS,
        editor: None,
    }
}

/// Create test resource state with sample data
fn create_test_resource_state() -> ResourceState {
    let state = ResourceState::new();

    // Add some test resources
    let resources = vec![
        ResourceInfo {
            api_group: None,
            native_health: None,
            managed_by: None,
            name: "my-kustomization".to_string(),
            namespace: "flux-system".to_string(),
            resource_type: "Kustomization".to_string(),
            age: Some(jiff::Timestamp::now() - jiff::SignedDuration::from_hours(2)),
            suspended: Some(false),
            ready: Some(true),
            message: Some("Applied revision: main@sha1:abc123".to_string()),
            revision: Some("main@sha1:abc123".to_string()),
            labels: HashMap::new(),
            annotations: HashMap::new(),
            last_reconciled: Some(jiff::Timestamp::now() - jiff::SignedDuration::from_mins(5)),
            reconciliation_history: vec![],
        },
        ResourceInfo {
            api_group: None,
            native_health: None,
            managed_by: None,
            name: "my-gitrepo".to_string(),
            namespace: "flux-system".to_string(),
            resource_type: "GitRepository".to_string(),
            age: Some(jiff::Timestamp::now() - jiff::SignedDuration::from_hours(1)),
            suspended: Some(false),
            ready: Some(true),
            message: Some("Fetched revision: main@sha1:def456".to_string()),
            revision: Some("main@sha1:def456".to_string()),
            labels: HashMap::new(),
            annotations: HashMap::new(),
            last_reconciled: Some(jiff::Timestamp::now() - jiff::SignedDuration::from_mins(2)),
            reconciliation_history: vec![],
        },
        ResourceInfo {
            api_group: None,
            native_health: None,
            managed_by: None,
            name: "my-helmrelease".to_string(),
            namespace: "default".to_string(),
            resource_type: "HelmRelease".to_string(),
            age: Some(jiff::Timestamp::now() - jiff::SignedDuration::from_hours(3)),
            suspended: Some(true),
            ready: Some(false),
            message: Some("Suspended".to_string()),
            revision: None,
            labels: HashMap::new(),
            annotations: HashMap::new(),
            last_reconciled: None,
            reconciliation_history: vec![],
        },
    ];

    for resource in resources {
        let key = format!(
            "{}:{}:{}",
            resource.resource_type, resource.namespace, resource.name
        );
        state.upsert(key, resource);
    }

    state
}

#[test]
fn test_render_header() {
    let state = create_test_resource_state();
    let theme = create_test_theme();
    let config = create_test_config();

    let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
    let controller_pods = ControllerPodState::default();

    terminal
        .draw(|frame| {
            let area = frame.area();
            render_header(
                frame,
                area,
                HeaderProps {
                    state: &state,
                    controller_pods: &controller_pods,
                    context: "test-context",
                    namespace: &None,
                    filter: "",
                    kind_filter: &flux9s::models::kind_filter::KindFilter::all(),
                    filtered_count: 3,
                    health_percentage: 66.67,
                    health_filter: None,
                    read_only: false,
                    no_icons: config.ui.no_icons,
                    browsing: None,
                    syncing: None,
                },
                &theme,
            );
        })
        .unwrap();

    assert_snapshot!(terminal.backend());
}

#[test]
fn test_render_header_with_namespace() {
    let state = create_test_resource_state();
    let theme = create_test_theme();
    let config = create_test_config();

    let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
    let controller_pods = ControllerPodState::default();

    terminal
        .draw(|frame| {
            let area = frame.area();
            render_header(
                frame,
                area,
                HeaderProps {
                    state: &state,
                    controller_pods: &controller_pods,
                    context: "test-context",
                    namespace: &Some("flux-system".to_string()),
                    filter: "",
                    kind_filter: &flux9s::models::kind_filter::KindFilter::all(),
                    filtered_count: 2,
                    health_percentage: 100.0,
                    health_filter: None,
                    read_only: false,
                    no_icons: config.ui.no_icons,
                    browsing: None,
                    syncing: None,
                },
                &theme,
            );
        })
        .unwrap();

    assert_snapshot!(terminal.backend());
}

#[test]
fn test_render_header_with_filter() {
    let state = create_test_resource_state();
    let theme = create_test_theme();
    let config = create_test_config();

    let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
    let controller_pods = ControllerPodState::default();

    terminal
        .draw(|frame| {
            let area = frame.area();
            render_header(
                frame,
                area,
                HeaderProps {
                    state: &state,
                    controller_pods: &controller_pods,
                    context: "test-context",
                    namespace: &None,
                    filter: "kustomization",
                    kind_filter: &flux9s::models::kind_filter::KindFilter::kind("Kustomization"),
                    filtered_count: 1,
                    health_percentage: 100.0,
                    health_filter: Some("healthy"),
                    read_only: false,
                    no_icons: config.ui.no_icons,
                    browsing: None,
                    syncing: None,
                },
                &theme,
            );
        })
        .unwrap();

    assert_snapshot!(terminal.backend());
}

#[test]
fn test_render_footer_navigation() {
    let theme = create_test_theme();
    let _config = create_test_config();

    let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();

    terminal
        .draw(|frame| {
            let area = frame.area();
            render_footer(
                frame,
                area,
                FooterProps {
                    command_mode: false,
                    command_buffer: "",
                    filter_mode: false,
                    filter: "",
                    search_input_mode: false,
                    search_query: "",
                    show_help: false,
                    show_quit_confirm: false,
                    confirmation_message: None,
                    status_message: &None,
                    nav_commands: &flux9s::tui::keybindings::get_navigation_commands(),
                },
                &theme,
            );
        })
        .unwrap();

    assert_snapshot!(terminal.backend());
}

#[test]
fn test_render_footer_command_mode() {
    let theme = create_test_theme();

    let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();

    terminal
        .draw(|frame| {
            let area = frame.area();
            render_footer(
                frame,
                area,
                FooterProps {
                    command_mode: true,
                    command_buffer: ":kustomization",
                    filter_mode: false,
                    filter: "",
                    search_input_mode: false,
                    search_query: "",
                    show_help: false,
                    show_quit_confirm: false,
                    confirmation_message: None,
                    status_message: &None,
                    nav_commands: &flux9s::tui::keybindings::get_navigation_commands(),
                },
                &theme,
            );
        })
        .unwrap();

    assert_snapshot!(terminal.backend());
}

#[test]
fn test_render_footer_filter_mode() {
    let theme = create_test_theme();

    let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();

    terminal
        .draw(|frame| {
            let area = frame.area();
            render_footer(
                frame,
                area,
                FooterProps {
                    command_mode: false,
                    command_buffer: "",
                    filter_mode: true,
                    filter: "my-",
                    search_input_mode: false,
                    search_query: "",
                    show_help: false,
                    show_quit_confirm: false,
                    confirmation_message: None,
                    status_message: &None,
                    nav_commands: &flux9s::tui::keybindings::get_navigation_commands(),
                },
                &theme,
            );
        })
        .unwrap();

    assert_snapshot!(terminal.backend());
}

#[test]
fn test_render_resource_list() {
    let state = create_test_resource_state();
    let theme = create_test_theme();
    let config = create_test_config();

    let mut resources: Vec<ResourceInfo> = state.all();
    // Sort for deterministic ordering: namespace, resource_type, name
    resources.sort_by(|a, b| {
        a.namespace
            .cmp(&b.namespace)
            .then_with(|| a.resource_type.cmp(&b.resource_type))
            .then_with(|| a.name.cmp(&b.name))
    });

    let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
    let mut scroll_offset = 0;

    terminal
        .draw(|frame| {
            let area = frame.area();
            let resource_objects = HashMap::new();
            render_resource_list(
                frame,
                area,
                ResourceListProps {
                    resources: &resources,
                    kind_filter: &flux9s::models::kind_filter::KindFilter::all(),
                    resource_objects: &resource_objects,
                    no_icons: config.ui.no_icons,
                    favorites: &HashSet::new(),
                    sort_field: SortField::Default,
                    sort_reverse: false,
                    access_notice: None,
                    notice: None,
                    syncing: None,
                },
                ListCursor::new(0, &mut scroll_offset),
                &theme,
            );
        })
        .unwrap();

    assert_snapshot!(terminal.backend());
}

#[test]
fn test_render_resource_list_with_selection() {
    let state = create_test_resource_state();
    let theme = create_test_theme();
    let config = create_test_config();

    let mut resources: Vec<ResourceInfo> = state.all();
    // Sort for deterministic ordering: namespace, resource_type, name
    resources.sort_by(|a, b| {
        a.namespace
            .cmp(&b.namespace)
            .then_with(|| a.resource_type.cmp(&b.resource_type))
            .then_with(|| a.name.cmp(&b.name))
    });

    let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
    let mut scroll_offset = 0;

    terminal
        .draw(|frame| {
            let area = frame.area();
            let resource_objects = HashMap::new();
            render_resource_list(
                frame,
                area,
                ResourceListProps {
                    resources: &resources,
                    kind_filter: &flux9s::models::kind_filter::KindFilter::all(),
                    resource_objects: &resource_objects,
                    no_icons: config.ui.no_icons,
                    favorites: &HashSet::new(),
                    sort_field: SortField::Default,
                    sort_reverse: false,
                    access_notice: None,
                    notice: None,
                    syncing: None,
                },
                ListCursor::new(
                    1, // Select second item
                    &mut scroll_offset,
                ),
                &theme,
            );
        })
        .unwrap();

    assert_snapshot!(terminal.backend());
}

#[test]
fn test_render_resource_list_with_resource_type_filter() {
    let state = create_test_resource_state();
    let theme = create_test_theme();
    let config = create_test_config();

    let resources: Vec<ResourceInfo> = state
        .all()
        .into_iter()
        .filter(|info| info.resource_type == "Kustomization")
        .collect();

    let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
    let mut scroll_offset = 0;

    terminal
        .draw(|frame| {
            let area = frame.area();
            let resource_objects = HashMap::new();
            render_resource_list(
                frame,
                area,
                ResourceListProps {
                    resources: &resources,
                    kind_filter: &flux9s::models::kind_filter::KindFilter::kind("Kustomization"),
                    resource_objects: &resource_objects,
                    no_icons: config.ui.no_icons,
                    favorites: &HashSet::new(),
                    sort_field: SortField::Default,
                    sort_reverse: false,
                    access_notice: None,
                    notice: None,
                    syncing: None,
                },
                ListCursor::new(0, &mut scroll_offset),
                &theme,
            );
        })
        .unwrap();

    assert_snapshot!(terminal.backend());
}

#[test]
fn test_render_resource_list_empty() {
    let theme = create_test_theme();
    let config = create_test_config();

    let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
    let mut scroll_offset = 0;

    terminal
        .draw(|frame| {
            let area = frame.area();
            let resource_objects = HashMap::new();
            render_resource_list(
                frame,
                area,
                ResourceListProps {
                    resources: &[],
                    kind_filter: &flux9s::models::kind_filter::KindFilter::all(),
                    resource_objects: &resource_objects,
                    no_icons: config.ui.no_icons,
                    favorites: &HashSet::new(),
                    sort_field: SortField::Default,
                    sort_reverse: false,
                    access_notice: None,
                    notice: None,
                    syncing: None,
                },
                ListCursor::new(0, &mut scroll_offset),
                &theme,
            );
        })
        .unwrap();

    assert_snapshot!(terminal.backend());
}

#[test]
fn test_render_resource_detail() {
    let state = create_test_resource_state();
    let theme = create_test_theme();

    let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();

    terminal
        .draw(|frame| {
            let area = frame.area();
            let resource_objects = HashMap::new();
            render_resource_detail(
                frame,
                area,
                &Some("Kustomization:flux-system:my-kustomization".to_string()),
                &state,
                &resource_objects,
                &theme,
            );
        })
        .unwrap();

    assert_snapshot!(terminal.backend());
}

#[test]
fn test_render_resource_detail_no_selection() {
    let state = create_test_resource_state();
    let theme = create_test_theme();

    let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();

    terminal
        .draw(|frame| {
            let area = frame.area();
            let resource_objects = HashMap::new();
            render_resource_detail(frame, area, &None, &state, &resource_objects, &theme);
        })
        .unwrap();

    assert_snapshot!(terminal.backend());
}

#[test]
fn test_render_resource_describe_with_data() {
    let state = create_test_resource_state();
    let theme = create_test_theme();

    let resource_json = serde_json::json!({
        "apiVersion": "kustomize.toolkit.fluxcd.io/v1",
        "kind": "Kustomization",
        "metadata": {
            "name": "my-kustomization",
            "namespace": "flux-system",
            "creationTimestamp": "2026-04-01T12:00:00Z",
            "generation": 3,
            "resourceVersion": "12345",
            "labels": {
                "app.kubernetes.io/name": "demo"
            },
            "annotations": {
                "reconcile.fluxcd.io/requestedAt": "2026-04-01T12:05:00Z"
            }
        },
        "spec": {
            "interval": "10m",
            "path": "./clusters/prod",
            "prune": true,
            "sourceRef": {
                "kind": "GitRepository",
                "name": "my-gitrepo"
            }
        },
        "status": {
            "conditions": [
                {
                    "type": "Ready",
                    "status": "True",
                    "reason": "ReconciliationSucceeded",
                    "message": "Applied revision: main@sha1:abc123"
                }
            ],
            "lastAppliedRevision": "main@sha1:abc123"
        }
    });

    // Include events so the snapshot covers the kubectl-style Events section
    let describe_data = flux9s::kube::fetch::DescribeData {
        object: resource_json,
        events: vec![
            flux9s::kube::events::KubeEventInfo::from_json(&serde_json::json!({
                "metadata": {"uid": "uid-1", "namespace": "flux-system"},
                "involvedObject": {
                    "kind": "Kustomization",
                    "namespace": "flux-system",
                    "name": "my-kustomization"
                },
                "type": "Normal",
                "reason": "ReconciliationSucceeded",
                "message": "Reconciliation finished in 500ms",
                "count": 3,
                "source": {"component": "kustomize-controller"}
            }))
            .unwrap(),
            flux9s::kube::events::KubeEventInfo::from_json(&serde_json::json!({
                "metadata": {"uid": "uid-2", "namespace": "flux-system"},
                "involvedObject": {
                    "kind": "Kustomization",
                    "namespace": "flux-system",
                    "name": "my-kustomization"
                },
                "type": "Warning",
                "reason": "HealthCheckFailed",
                "message": "timeout waiting for deployment\nDeployment/podinfo status: 'InProgress'",
                "count": 1,
                "source": {"component": "kustomize-controller"}
            }))
            .unwrap(),
        ],
        events_error: None,
        managed_by: None,
    };

    let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
    let mut describe_scroll_offset = 0;

    terminal
        .draw(|frame| {
            let area = frame.area();
            let resource_objects = HashMap::new();
            render_resource_describe(
                frame,
                area,
                Watched {
                    key: &Some("Kustomization:flux-system:my-kustomization".to_string()),
                    state: &state,
                    objects: &resource_objects,
                },
                Fetched::new(Some(&describe_data), false),
                false,
                TextScroll::new(&mut describe_scroll_offset, &mut TextSearchState::default()),
                &theme,
            );
        })
        .unwrap();

    assert_snapshot!(terminal.backend());
}

#[test]
fn test_render_resource_yaml_no_selection() {
    let state = create_test_resource_state();
    let theme = create_test_theme();

    let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
    let mut yaml_scroll_offset = 0;

    terminal
        .draw(|frame| {
            let area = frame.area();
            let resource_objects = HashMap::new();
            render_resource_yaml(
                frame,
                area,
                Watched {
                    key: &None,
                    state: &state,
                    objects: &resource_objects,
                },
                Fetched::new(None, false),
                TextScroll::new(&mut yaml_scroll_offset, &mut TextSearchState::default()),
                &theme,
            );
        })
        .unwrap();

    assert_snapshot!(terminal.backend());
}

#[test]
fn test_render_resource_yaml_pending() {
    let state = create_test_resource_state();
    let theme = create_test_theme();

    let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
    let mut yaml_scroll_offset = 0;

    terminal
        .draw(|frame| {
            let area = frame.area();
            let resource_objects = HashMap::new();
            render_resource_yaml(
                frame,
                area,
                Watched {
                    key: &Some("Kustomization:flux-system:my-kustomization".to_string()),
                    state: &state,
                    objects: &resource_objects,
                },
                Fetched::new(None, true),
                TextScroll::new(&mut yaml_scroll_offset, &mut TextSearchState::default()),
                &theme,
            );
        })
        .unwrap();

    assert_snapshot!(terminal.backend());
}

#[test]
fn test_render_resource_yaml_with_data() {
    let state = create_test_resource_state();
    let theme = create_test_theme();

    // Create a sample resource JSON
    let resource_json = serde_json::json!({
        "apiVersion": "kustomize.toolkit.fluxcd.io/v1",
        "kind": "Kustomization",
        "metadata": {
            "name": "my-kustomization",
            "namespace": "flux-system"
        },
        "spec": {
            "path": "./kustomize",
            "sourceRef": {
                "kind": "GitRepository",
                "name": "my-gitrepo"
            }
        },
        "status": {
            "conditions": [
                {
                    "type": "Ready",
                    "status": "True",
                    "message": "Applied revision: main@sha1:abc123"
                }
            ]
        }
    });

    let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
    let mut yaml_scroll_offset = 0;

    terminal
        .draw(|frame| {
            let area = frame.area();
            let resource_objects = HashMap::new();
            render_resource_yaml(
                frame,
                area,
                Watched {
                    key: &Some("Kustomization:flux-system:my-kustomization".to_string()),
                    state: &state,
                    objects: &resource_objects,
                },
                Fetched::new(Some(&resource_json), false),
                TextScroll::new(&mut yaml_scroll_offset, &mut TextSearchState::default()),
                &theme,
            );
        })
        .unwrap();

    assert_snapshot!(terminal.backend());
}

#[test]
fn test_render_footer_connection_error() {
    let theme = create_test_theme();

    let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();

    terminal
        .draw(|frame| {
            let area = frame.area();
            render_footer(
                frame,
                area,
                FooterProps {
                    command_mode: false,
                    command_buffer: "",
                    filter_mode: false,
                    filter: "",
                    search_input_mode: false,
                    search_query: "",
                    show_help: false,
                    show_quit_confirm: false,
                    confirmation_message: None,
                    status_message: &None,
                    nav_commands: &flux9s::tui::keybindings::get_connection_error_commands(),
                },
                &theme,
            );
        })
        .unwrap();

    assert_snapshot!(terminal.backend());
}
