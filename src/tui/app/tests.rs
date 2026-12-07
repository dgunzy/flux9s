//! App-level behaviour tests driven through `handle_key` / `execute_command`.

use super::core::App;
use super::events::native_edit_message;
use super::state::{Confirmation, PendingOperation, TraceRequest, View};
use crate::config::{Config, UiConfig};
use crate::kube::objects::ObjectRef;
use crate::models::kind_filter::KindFilter;
use crate::tui::Theme;
use crate::tui::app::state::{HealthFilter, NavEntry};
use crate::watcher::ResourceKey;
use crate::watcher::{ResourceInfo, ResourceState};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};
use std::collections::HashMap;

fn make_key(code: KeyCode) -> KeyEvent {
    KeyEvent {
        code,
        modifiers: KeyModifiers::NONE,
        kind: KeyEventKind::Press,
        state: KeyEventState::NONE,
    }
}

fn make_ctrl_key(code: KeyCode) -> KeyEvent {
    KeyEvent {
        code,
        modifiers: KeyModifiers::CONTROL,
        kind: KeyEventKind::Press,
        state: KeyEventState::NONE,
    }
}

fn create_test_app(read_only: bool) -> App {
    let state = ResourceState::new();
    let config = Config {
        read_only,
        default_namespace: "".to_string(),
        default_controller_namespace: "".to_string(),
        discover_flux_resources: false,
        native_resources: true,
        metrics_source: crate::kube::metrics::MetricsSourceSetting::Auto,
        namespace_hotkeys: vec![],
        ui: UiConfig {
            enable_mouse: false,
            headless: false,
            no_icons: false,
            skin: "default".to_string(),
            skin_read_only: None,
            splashless: true,
            rbac_warnings: true,
        },
        context_skins: HashMap::new(),
        cluster: HashMap::new(),
        favorites: vec![],
        default_resource_filter: None,
        views: Default::default(),
        ownership: Default::default(),
        default_sort: None,
        connect_timeout_seconds: crate::kube::health::DEFAULT_CONNECT_TIMEOUT_SECS,
        editor: None,
    };
    let theme = Theme::default();
    App::new(state, "test-context".to_string(), None, config, theme)
}

fn add_resource(app: &mut App) {
    let resource = ResourceInfo {
        api_group: None,
        native_health: None,
        managed_by: None,
        name: "my-kustomization".to_string(),
        namespace: "flux-system".to_string(),
        resource_type: "Kustomization".to_string(),
        age: None,
        suspended: Some(false),
        ready: Some(true),
        message: Some("Applied revision".to_string()),
        revision: Some("main@sha1:abc123".to_string()),
        labels: HashMap::new(),
        annotations: HashMap::new(),
        last_reconciled: None,
        reconciliation_history: vec![],
    };
    app.state.upsert(
        crate::watcher::ResourceKey::new(
            &resource.resource_type,
            &resource.namespace,
            &resource.name,
        )
        .to_key_string(),
        resource,
    );
}

fn add_helm_release(app: &mut App) {
    let resource = ResourceInfo {
        api_group: None,
        native_health: None,
        managed_by: None,
        name: "podinfo".to_string(),
        namespace: "apps".to_string(),
        resource_type: "HelmRelease".to_string(),
        age: None,
        suspended: Some(false),
        ready: Some(true),
        message: None,
        revision: None,
        labels: HashMap::new(),
        annotations: HashMap::new(),
        last_reconciled: None,
        reconciliation_history: vec![],
    };
    app.state.upsert(
        crate::watcher::ResourceKey::new(
            &resource.resource_type,
            &resource.namespace,
            &resource.name,
        )
        .to_key_string(),
        resource,
    );
}

#[test]
fn v_opens_live_values_for_helm_release_and_x_toggles_secrets() {
    let mut app = create_test_app(false);
    add_helm_release(&mut app);
    app.view_state.current_view = View::ResourceList;

    app.handle_key(make_key(KeyCode::Char('v')));

    assert_eq!(app.view_state.current_view, View::HelmValues);
    let request = app.async_state.helm_values.pending().cloned().unwrap();
    assert_eq!(request.key.to_key_string(), "HelmRelease:apps:podinfo");
    assert!(!request.reveal_secrets);
    // Flux operations still target the release from the values view.
    assert_eq!(
        app.view_target().map(|rk| rk.to_key_string()),
        Some("HelmRelease:apps:podinfo".to_string())
    );

    app.handle_key(make_key(KeyCode::Char('x')));
    assert!(
        app.async_state
            .helm_values
            .pending()
            .is_some_and(|r| r.reveal_secrets)
    );

    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(app.view_state.current_view, View::ResourceList);
    assert!(!app.async_state.helm_values.is_loading(), "watch stopped");
}

#[test]
fn v_on_non_helm_release_explains() {
    let mut app = create_test_app(false);
    add_resource(&mut app); // a Kustomization
    app.view_state.current_view = View::ResourceList;

    app.handle_key(make_key(KeyCode::Char('v')));

    assert_eq!(app.view_state.current_view, View::ResourceList);
    assert!(
        app.ui_state
            .status_message
            .as_ref()
            .is_some_and(|(msg, err)| *err && msg.contains("only available for HelmReleases"))
    );
}

#[test]
fn test_d_opens_describe_view() {
    let mut app = create_test_app(false);
    add_resource(&mut app);
    app.view_state.current_view = View::ResourceList;

    let result = app.handle_key(make_key(KeyCode::Char('d')));

    assert_eq!(result, None);
    assert_eq!(app.view_state.current_view, View::ResourceDescribe);
    assert_eq!(
        app.async_state
            .describe
            .pending()
            .map(|t| t.to_resource_key().to_key_string())
            .as_deref(),
        Some("Kustomization:flux-system:my-kustomization")
    );
    assert!(app.async_state.confirmation_pending.is_none());
}

#[test]
fn test_ctrl_d_still_requires_delete_confirmation() {
    let mut app = create_test_app(false);
    add_resource(&mut app);
    app.view_state.current_view = View::ResourceList;

    let result = app.handle_key(make_ctrl_key(KeyCode::Char('d')));

    assert_eq!(result, None);
    assert!(app.async_state.confirmation_pending.is_some());
    assert_eq!(app.view_state.current_view, View::ResourceList);
    assert!(app.async_state.operation.pending().is_none());
}

#[test]
fn test_ctrl_d_is_blocked_in_readonly_mode() {
    let mut app = create_test_app(true);
    add_resource(&mut app);
    app.view_state.current_view = View::ResourceList;

    let result = app.handle_key(make_ctrl_key(KeyCode::Char('d')));

    assert_eq!(result, None);
    assert!(app.async_state.confirmation_pending.is_none());
    assert_eq!(
        app.ui_state.status_message,
        Some((
            crate::constants::READ_ONLY_WRITE_ACTION_MESSAGE.to_string(),
            true,
        ))
    );
}

#[test]
fn test_delete_confirmation_still_blocks_execution_in_readonly_mode() {
    let mut app = create_test_app(true);
    app.async_state.confirmation_pending = Some(Confirmation::Flux(PendingOperation::new(
        "Kustomization".to_string(),
        "flux-system".to_string(),
        "my-kustomization".to_string(),
        'd',
    )));

    let result = app.handle_key(make_key(KeyCode::Char('y')));

    assert_eq!(result, None);
    assert!(app.async_state.confirmation_pending.is_none());
    assert!(app.async_state.operation.pending().is_none());
    assert_eq!(
        app.ui_state.status_message,
        Some((
            crate::constants::READ_ONLY_WRITE_ACTION_MESSAGE.to_string(),
            true,
        ))
    );
}

#[test]
fn test_ctx_command_sets_pending_context_switch() {
    let mut app = create_test_app(false);
    app.ui_state.command_buffer = "ctx new-context-xyz".to_string();

    let result = app.execute_command();

    assert_eq!(result, None);
    assert_eq!(
        app.pending_context_switch,
        Some("new-context-xyz".to_string())
    );
    assert_eq!(
        app.ui_state.status_message,
        Some((
            "Switching to context 'new-context-xyz'...".to_string(),
            false
        ))
    );
}

#[test]
fn table_command_healthy_sets_filter() {
    let mut app = create_test_app(false);
    app.ui_state.command_buffer = "healthy".to_string();

    assert_eq!(app.execute_command(), None);
    assert_eq!(app.view_state.health_filter, HealthFilter::Healthy);
}

#[test]
fn table_command_suspended_filters_to_suspended_resources() {
    let mut app = create_test_app(false);
    add_resource(&mut app);
    let suspended = ResourceInfo {
        api_group: None,
        native_health: None,
        managed_by: None,
        name: "paused".to_string(),
        namespace: "flux-system".to_string(),
        resource_type: "Kustomization".to_string(),
        age: None,
        suspended: Some(true),
        ready: Some(true),
        message: None,
        revision: None,
        labels: HashMap::new(),
        annotations: HashMap::new(),
        last_reconciled: None,
        reconciliation_history: vec![],
    };
    app.state.upsert(
        crate::watcher::ResourceKey::new(
            &suspended.resource_type,
            &suspended.namespace,
            &suspended.name,
        )
        .to_key_string(),
        suspended,
    );
    app.ui_state.command_buffer = "suspended".to_string();

    assert_eq!(app.execute_command(), None);
    assert_eq!(app.view_state.health_filter, HealthFilter::Suspended);
    let names: Vec<String> = app
        .get_filtered_resources()
        .into_iter()
        .map(|r| r.name)
        .collect();
    assert_eq!(names, vec!["paused".to_string()]);

    app.ui_state.command_buffer = "all".to_string();
    assert_eq!(app.execute_command(), None);
    assert_eq!(app.view_state.health_filter, HealthFilter::All);
    assert_eq!(app.get_filtered_resources().len(), 2);
}

#[test]
fn table_command_all_clears_filters() {
    let mut app = create_test_app(false);
    app.view_state.kind_filter = KindFilter::kind("Kustomization");
    app.view_state.health_filter = HealthFilter::Unhealthy;
    app.ui_state.command_buffer = "all".to_string();

    assert_eq!(app.execute_command(), None);
    assert!(app.view_state.kind_filter.is_all());
    assert_eq!(app.view_state.health_filter, HealthFilter::All);
}

#[test]
fn table_command_favorites_switches_view() {
    let mut app = create_test_app(false);
    app.ui_state.command_buffer = "favorites".to_string();

    assert_eq!(app.execute_command(), None);
    assert_eq!(app.view_state.current_view, View::ResourceFavorites);
}

#[test]
fn quit_command_returns_true() {
    let mut app = create_test_app(false);
    app.ui_state.command_buffer = "q".to_string();
    assert_eq!(app.execute_command(), Some(true));
}

#[test]
fn unknown_command_reports_error() {
    let mut app = create_test_app(false);
    app.ui_state.command_buffer = "definitely-not-a-command".to_string();

    assert_eq!(app.execute_command(), None);
    let (msg, is_error) = app.ui_state.status_message.clone().unwrap();
    assert!(is_error);
    assert!(msg.contains("Unknown command"));
}

#[test]
fn readonly_command_toggles_mode() {
    let mut app = create_test_app(false);
    assert!(!app.config.read_only);

    app.ui_state.command_buffer = "readonly".to_string();
    assert_eq!(app.execute_command(), None);
    assert!(app.config.read_only);

    app.ui_state.command_buffer = "readonly".to_string();
    assert_eq!(app.execute_command(), None);
    assert!(!app.config.read_only);
}

#[test]
fn test_sort_keys_in_list_view() {
    use crate::tui::app::state::SortField;
    let mut app = create_test_app(false);
    assert_eq!(app.view_state.current_view, View::ResourceList);

    app.handle_key(make_key(KeyCode::Char('N')));
    assert_eq!(app.view_state.sort_field, SortField::Name);
    assert!(!app.view_state.sort_reverse);

    app.handle_key(make_key(KeyCode::Char('N')));
    assert!(app.view_state.sort_reverse);

    app.handle_key(make_key(KeyCode::Char('A')));
    assert_eq!(app.view_state.sort_field, SortField::Age);
    assert!(!app.view_state.sort_reverse);

    app.handle_key(make_key(KeyCode::Char('S')));
    assert_eq!(app.view_state.sort_field, SortField::Status);
    app.handle_key(make_key(KeyCode::Char('T')));
    assert_eq!(app.view_state.sort_field, SortField::Type);
}

#[test]
fn test_sort_keys_ignored_outside_list_views() {
    use crate::tui::app::state::SortField;
    let mut app = create_test_app(false);
    app.view_state.current_view = View::ResourceYAML;

    app.handle_key(make_key(KeyCode::Char('A')));
    assert_eq!(app.view_state.sort_field, SortField::Default);
}

#[test]
fn test_text_search_input_flow_in_yaml_view() {
    let mut app = create_test_app(false);
    app.view_state.current_view = View::ResourceYAML;

    // '/' opens search input
    app.handle_key(make_key(KeyCode::Char('/')));
    assert!(app.view_state.text_search.input_mode);
    // Filter mode must NOT be entered in text views
    assert!(!app.view_state.filter_mode);

    // Type a query and apply it
    app.handle_key(make_key(KeyCode::Char('a')));
    app.handle_key(make_key(KeyCode::Char('b')));
    app.handle_key(make_key(KeyCode::Backspace));
    app.handle_key(make_key(KeyCode::Enter));
    assert!(!app.view_state.text_search.input_mode);
    assert_eq!(app.view_state.text_search.query, "a");
    assert!(app.view_state.text_search.pending_jump);

    // Esc clears the active search before navigating back
    app.handle_key(make_key(KeyCode::Esc));
    assert!(app.view_state.text_search.query.is_empty());
    assert_eq!(app.view_state.current_view, View::ResourceYAML);

    // Second Esc navigates back to the list
    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(app.view_state.current_view, View::ResourceList);
}

#[test]
fn test_text_search_next_prev_match_keys() {
    let mut app = create_test_app(false);
    app.view_state.current_view = View::ResourceDescribe;
    app.view_state.text_search.query = "spec".to_string();
    app.view_state.text_search.total_matches = 3;
    app.view_state.text_search.current_match = 0;

    app.handle_key(make_key(KeyCode::Char('n')));
    assert_eq!(app.view_state.text_search.current_match, 1);
    assert!(app.view_state.text_search.pending_jump);

    // 'N' wraps backwards from 1 -> 0 -> 2
    app.handle_key(make_key(KeyCode::Char('N')));
    app.handle_key(make_key(KeyCode::Char('N')));
    assert_eq!(app.view_state.text_search.current_match, 2);
}

#[test]
fn test_slash_in_list_view_still_enters_filter_mode() {
    let mut app = create_test_app(false);
    assert_eq!(app.view_state.current_view, View::ResourceList);

    app.handle_key(make_key(KeyCode::Char('/')));
    assert!(app.view_state.filter_mode);
    assert!(!app.view_state.text_search.input_mode);
}

// --- Graph view focus navigation -------------------------------------

fn graph_node(
    kind: &str,
    name: &str,
    node_type: crate::trace::NodeType,
) -> crate::trace::GraphNode {
    crate::trace::GraphNode {
        id: format!("{}:flux-system:{}", kind, name),
        kind: kind.to_string(),
        name: name.to_string(),
        namespace: "flux-system".to_string(),
        node_type,
        ready: None,
        position: None,
        description: None,
    }
}

/// Build a small graph: a source (watched), the object (watched), and a
/// workload group (aggregate). Returns the app already on the graph view.
fn app_on_graph() -> App {
    use crate::trace::{NodeType, ResourceGraph};

    let mut app = create_test_app(false);
    add_resource(&mut app); // Kustomization:flux-system:my-kustomization (watched)

    let mut graph = ResourceGraph::new();
    // idx 0: object (layer 3) — matches the watched resource
    graph.add_node(graph_node(
        "Kustomization",
        "my-kustomization",
        NodeType::Object,
    ));
    // idx 1: source (layer 1) — not in the watched state
    graph.add_node(graph_node("GitRepository", "my-repo", NodeType::Source));
    // idx 2: workload group (layer 5) — aggregate, not navigable
    graph.add_node(graph_node(
        "Workloads",
        "Workloads (1)",
        NodeType::WorkloadGroup,
    ));

    app.set_graph_result(graph);
    app.view_state.current_view = View::ResourceGraph;
    app
}

#[test]
fn graph_focus_starts_on_object_node() {
    let app = app_on_graph();
    // object_node_index() == 0 in app_on_graph's graph
    assert_eq!(app.view_state.graph_focus_index, Some(0));
}

#[test]
fn graph_j_k_move_focus_in_visual_order() {
    let mut app = app_on_graph();
    // Visual order by layer: source(1), object(0), workload group(2).
    // Focus starts on the object (pos 1 in that order).
    app.handle_key(make_key(KeyCode::Char('j'))); // down -> workload group
    assert_eq!(app.view_state.graph_focus_index, Some(2));

    app.handle_key(make_key(KeyCode::Char('j'))); // clamp at the bottom
    assert_eq!(app.view_state.graph_focus_index, Some(2));

    app.handle_key(make_key(KeyCode::Char('k'))); // up -> object
    assert_eq!(app.view_state.graph_focus_index, Some(0));
    app.handle_key(make_key(KeyCode::Char('k'))); // up -> source
    assert_eq!(app.view_state.graph_focus_index, Some(1));
    app.handle_key(make_key(KeyCode::Char('k'))); // clamp at the top
    assert_eq!(app.view_state.graph_focus_index, Some(1));
}

#[test]
fn graph_enter_navigates_into_watched_node_and_esc_returns_to_graph() {
    let mut app = app_on_graph();
    // Focus is on the object node, which is in the watched state.
    app.handle_key(make_key(KeyCode::Enter));

    assert_eq!(app.view_state.current_view, View::ResourceDetail);
    assert_eq!(
        app.selection_state.selected_resource_key.as_deref(),
        Some("Kustomization:flux-system:my-kustomization")
    );
    assert_eq!(app.back_target(), Some(View::ResourceGraph));

    // Esc from the detail view returns to the graph, not the list.
    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(app.view_state.current_view, View::ResourceGraph);
    // Focus is preserved so the user lands back where they were.
    assert_eq!(app.view_state.graph_focus_index, Some(0));
}

#[test]
fn graph_enter_on_unwatched_node_shows_message_and_stays() {
    let mut app = app_on_graph();
    app.view_state.graph_focus_index = Some(1); // the source, not in state

    app.handle_key(make_key(KeyCode::Enter));

    assert_eq!(app.view_state.current_view, View::ResourceGraph);
    assert!(app.ui_state.status_message.is_some());
}

#[test]
fn graph_enter_on_aggregate_node_shows_message_and_stays() {
    let mut app = app_on_graph();
    app.view_state.graph_focus_index = Some(2); // the workload group aggregate

    app.handle_key(make_key(KeyCode::Enter));

    assert_eq!(app.view_state.current_view, View::ResourceGraph);
    assert!(app.ui_state.status_message.is_some());
}

#[test]
fn list_enter_returns_to_the_list_after_a_graph_drill_down() {
    let mut app = app_on_graph();
    // Drill in from the graph and back out to the list.
    app.handle_key(make_key(KeyCode::Enter));
    app.handle_key(make_key(KeyCode::Esc));
    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(app.view_state.current_view, View::ResourceList);

    // Now open a resource the normal way: Esc returns to the list.
    app.view_state.selected_index = 0;
    app.handle_key(make_key(KeyCode::Enter));
    assert_eq!(app.view_state.current_view, View::ResourceDetail);
    assert_eq!(app.back_target(), Some(View::ResourceList));
    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(app.view_state.current_view, View::ResourceList);
}

fn add_kube_event(app: &mut App, uid: &str, kind: &str, name: &str) {
    let info = crate::kube::events::KubeEventInfo::from_json(&serde_json::json!({
        "metadata": {"uid": uid, "namespace": "flux-system"},
        "involvedObject": {
            "kind": kind,
            "namespace": "flux-system",
            "name": name
        },
        "type": "Normal",
        "reason": "Test",
        "message": "test",
        "lastTimestamp": "2026-07-01T12:30:00Z"
    }))
    .unwrap();
    app.kube_events.upsert(info);
}

#[test]
fn events_command_opens_event_list_view() {
    let mut app = create_test_app(false);
    app.ui_state.command_buffer = "events".to_string();

    let result = app.execute_command();

    assert_eq!(result, None);
    assert_eq!(app.view_state.current_view, View::EventList);
}

#[test]
fn esc_from_event_list_returns_to_resource_list_and_clears_feed() {
    let mut app = create_test_app(false);
    add_kube_event(&mut app, "uid-1", "Kustomization", "my-kustomization");
    app.view_state.current_view = View::EventList;

    let result = app.handle_key(make_key(KeyCode::Esc));

    assert_eq!(result, None);
    assert_eq!(app.view_state.current_view, View::ResourceList);
    assert!(
        app.kube_events.is_empty(),
        "leaving the events view drops the collected feed"
    );
}

#[test]
fn enter_on_event_opens_watched_resource_detail() {
    let mut app = create_test_app(false);
    add_resource(&mut app);
    add_kube_event(&mut app, "uid-1", "Kustomization", "my-kustomization");
    app.view_state.current_view = View::EventList;
    app.view_state.selected_index = 0;

    app.handle_key(make_key(KeyCode::Enter));

    assert_eq!(app.view_state.current_view, View::ResourceDetail);
    assert_eq!(
        app.selection_state.selected_resource_key.as_deref(),
        Some("Kustomization:flux-system:my-kustomization")
    );
    // Back returns to the events feed, not the resource list
    assert_eq!(app.back_target(), Some(View::EventList));
    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(app.view_state.current_view, View::EventList);
}

#[test]
fn enter_on_event_for_unwatched_object_stays_in_event_list() {
    let mut app = create_test_app(false);
    add_kube_event(&mut app, "uid-1", "Pod", "some-pod");
    app.view_state.current_view = View::EventList;
    app.view_state.selected_index = 0;

    app.handle_key(make_key(KeyCode::Enter));

    assert_eq!(app.view_state.current_view, View::EventList);
    assert!(
        app.ui_state
            .status_message
            .as_ref()
            .is_some_and(|(msg, _)| msg.contains("Pod/some-pod")
                && msg.contains("ns: flux-system")
                && msg.contains("y/d")),
        "names the object + namespace and points at y/d"
    );
}

#[test]
fn all_command_returns_from_event_list_and_clears_filters() {
    let mut app = create_test_app(false);
    add_kube_event(&mut app, "uid-1", "Kustomization", "my-kustomization");
    app.view_state.current_view = View::EventList;
    app.view_state.kind_filter = KindFilter::kind("HelmChart");
    app.view_state.health_filter = HealthFilter::Unhealthy;

    app.ui_state.command_buffer = "all".to_string();
    let result = app.execute_command();

    assert_eq!(result, None);
    assert_eq!(app.view_state.current_view, View::ResourceList);
    assert!(app.view_state.kind_filter.is_all());
    assert_eq!(app.view_state.health_filter, HealthFilter::All);
    assert!(
        app.kube_events.is_empty(),
        "leaving the events view via :all drops the feed"
    );
}

#[test]
fn y_and_d_work_from_event_list_on_involved_object() {
    let mut app = create_test_app(false);
    add_kube_event(&mut app, "uid-1", "Kustomization", "my-kustomization");
    app.view_state.current_view = View::EventList;
    app.view_state.selected_index = 0;

    app.handle_key(make_key(KeyCode::Char('y')));

    assert_eq!(app.view_state.current_view, View::ResourceYAML);
    assert_eq!(
        app.async_state
            .yaml
            .pending()
            .map(|t| t.to_resource_key().to_key_string())
            .as_deref(),
        Some("Kustomization:flux-system:my-kustomization")
    );
    // Back returns to the events feed, not the resource list
    assert_eq!(app.back_target(), Some(View::EventList));
    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(app.view_state.current_view, View::EventList);

    app.handle_key(make_key(KeyCode::Char('d')));
    assert_eq!(app.view_state.current_view, View::ResourceDescribe);
    assert_eq!(
        app.async_state
            .describe
            .pending()
            .map(|t| t.to_resource_key().to_key_string())
            .as_deref(),
        Some("Kustomization:flux-system:my-kustomization")
    );
}

#[test]
fn view_target_resolves_current_resource_from_every_view() {
    let mut app = create_test_app(false);
    add_resource(&mut app);
    add_kube_event(&mut app, "uid-1", "Kustomization", "my-kustomization");

    // Events feed: the selected event's involved object — including for
    // operations/trace/graph/history, which resolve via get_current_resource
    app.view_state.current_view = View::EventList;
    app.view_state.selected_index = 0;
    assert_eq!(
        app.view_target().map(|rk| rk.to_key_string()).as_deref(),
        Some("Kustomization:flux-system:my-kustomization")
    );
    assert!(
        app.get_current_resource()
            .is_some_and(|r| r.name == "my-kustomization"),
        "watched involved objects resolve for operations from the events feed"
    );

    // Resource list: the selected row
    app.view_state.current_view = View::ResourceList;
    assert_eq!(
        app.view_target().map(|rk| rk.to_key_string()).as_deref(),
        Some("Kustomization:flux-system:my-kustomization")
    );

    // Nested views: the stored selection
    app.selection_state.selected_resource_key =
        Some("Kustomization:flux-system:my-kustomization".to_string());
    for view in [
        View::ResourceDetail,
        View::ResourceDescribe,
        View::ResourceYAML,
        View::ResourceTrace,
        View::ResourceHistory,
    ] {
        app.view_state.current_view = view;
        assert!(app.view_target().is_some(), "{view:?} should resolve");
    }
}

#[test]
fn yaml_from_focused_graph_node_returns_to_graph_on_esc() {
    let mut app = app_on_graph();
    // Focus starts on the object node (a real resource)
    app.handle_key(make_key(KeyCode::Char('y')));

    assert_eq!(app.view_state.current_view, View::ResourceYAML);
    assert_eq!(
        app.async_state
            .yaml
            .pending()
            .map(|t| t.to_resource_key().to_key_string())
            .as_deref(),
        Some("Kustomization:flux-system:my-kustomization")
    );

    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(
        app.view_state.current_view,
        View::ResourceGraph,
        "Back from a view opened off a graph node returns to the graph"
    );
}

#[test]
fn yaml_on_aggregate_graph_node_does_nothing() {
    let mut app = app_on_graph();
    // Move focus to the workload group (aggregate) node
    app.view_state.graph_focus_index = Some(2);

    app.handle_key(make_key(KeyCode::Char('y')));

    assert_eq!(app.view_state.current_view, View::ResourceGraph);
    assert!(app.async_state.yaml.pending().is_none());
}

#[test]
fn event_list_filter_narrows_feed() {
    let mut app = create_test_app(false);
    add_kube_event(&mut app, "uid-1", "Kustomization", "podinfo");
    add_kube_event(&mut app, "uid-2", "HelmRelease", "cert-manager");
    app.view_state.current_view = View::EventList;

    app.view_state.filter = "helmrelease".to_string();
    let filtered = app.filtered_kube_events();
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].involved_name, "cert-manager");

    app.view_state.filter.clear();
    assert_eq!(app.filtered_kube_events().len(), 2);
}

fn add_controller_pod(app: &mut App, name: &str) {
    app.controller_pods.upsert_pod(
        name.to_string(),
        crate::tui::app::state::ControllerPodInfo {
            name: name.to_string(),
            ready: true,
            version: Some("v1.0.0".to_string()),
        },
    );
}

#[test]
fn logs_command_matches_pod_by_exact_name_and_prefix() {
    let mut app = create_test_app(false);
    add_controller_pod(&mut app, "source-controller-abc123");
    add_controller_pod(&mut app, "source-watcher-def456");

    // Unique prefix opens the log view
    app.ui_state.command_buffer = "logs source-c".to_string();
    app.execute_command();
    assert_eq!(app.view_state.current_view, View::Logs);
    assert!(app.logs.follow, "streams start in follow mode");

    // Back stops the session and returns to the list
    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(app.view_state.current_view, View::ResourceList);
    assert!(app.logs.session.is_none(), "Esc stops the stream");

    // Ambiguous prefix ("source" matches both pods) does not open a stream
    app.ui_state.command_buffer = "logs source".to_string();
    app.execute_command();
    assert_eq!(app.view_state.current_view, View::ResourceList);

    // No match reports an error
    app.ui_state.command_buffer = "logs nonexistent".to_string();
    app.execute_command();
    assert!(
        app.ui_state
            .status_message
            .as_ref()
            .is_some_and(|(msg, is_err)| *is_err && msg.contains("nonexistent"))
    );
}

#[test]
fn logs_command_without_arg_opens_pod_submenu() {
    let mut app = create_test_app(false);

    // No pods discovered yet: error message, no submenu
    app.ui_state.command_buffer = "logs".to_string();
    app.execute_command();
    assert!(app.view_state.submenu_state.is_none());
    assert!(app.ui_state.status_message.is_some());

    add_controller_pod(&mut app, "helm-controller-xyz");
    app.ui_state.command_buffer = "logs".to_string();
    app.execute_command();
    let submenu = app
        .view_state
        .submenu_state
        .as_ref()
        .expect("submenu opens");
    assert_eq!(submenu.command, "logs");
    assert_eq!(submenu.items.len(), 1);

    // Selecting a pod opens the log view
    app.handle_key(make_key(KeyCode::Enter));
    assert_eq!(app.view_state.current_view, View::Logs);
    assert!(app.view_state.submenu_state.is_none());
}

#[test]
fn log_view_scrolling_pauses_follow_and_g_resumes() {
    let mut app = create_test_app(false);
    add_controller_pod(&mut app, "source-controller-abc");
    app.ui_state.command_buffer = "logs source-controller-abc".to_string();
    app.execute_command();
    assert!(app.logs.follow);

    app.handle_key(make_key(KeyCode::Char('k')));
    assert!(!app.logs.follow, "scrolling up pauses following");

    app.handle_key(make_key(KeyCode::Char('G')));
    assert!(app.logs.follow, "G resumes following");
}

#[test]
fn logs_from_event_list_returns_to_event_list() {
    let mut app = create_test_app(false);
    add_controller_pod(&mut app, "source-controller-abc");
    app.view_state.current_view = View::EventList;

    app.ui_state.command_buffer = "logs source-controller-abc".to_string();
    app.execute_command();
    assert_eq!(app.view_state.current_view, View::Logs);

    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(
        app.view_state.current_view,
        View::EventList,
        "Back returns to the events feed logs were opened from"
    );
}

/// Build an app on a graph whose workload group carries two encoded
/// workload rows (the #194 drill-down entry point).
fn app_on_graph_with_workloads() -> App {
    use crate::kube::workloads::WorkloadRef;
    use crate::trace::{NodeType, ResourceGraph};

    let mut app = create_test_app(false);
    add_resource(&mut app);

    let lines = [
        WorkloadRef {
            kind: "Deployment".to_string(),
            name: "podinfo".to_string(),
            namespace: "flux-system".to_string(),
            indicator: "\u{25cf}".to_string(),
            status: "Replicas: 1/1".to_string(),
            api_version: "apps/v1".to_string(),
        },
        WorkloadRef {
            kind: "StatefulSet".to_string(),
            name: "redis".to_string(),
            namespace: "flux-system".to_string(),
            indicator: "\u{25cb}".to_string(),
            status: "Replicas: 0/1".to_string(),
            api_version: "apps/v1".to_string(),
        },
    ]
    .iter()
    .map(WorkloadRef::to_graph_line)
    .collect::<Vec<_>>()
    .join("\n");

    let mut graph = ResourceGraph::new();
    graph.add_node(graph_node(
        "Kustomization",
        "my-kustomization",
        NodeType::Object,
    ));
    let mut group = graph_node("Workloads", "Workloads (2)", NodeType::WorkloadGroup);
    group.description = Some(lines);
    graph.add_node(group);
    app.set_graph_result(graph);
    app.view_state.current_view = View::ResourceGraph;
    app.view_state.graph_focus_index = Some(1);
    app
}

#[test]
fn workload_group_enter_opens_workload_list() {
    let mut app = app_on_graph_with_workloads();

    app.handle_key(make_key(KeyCode::Enter));

    assert_eq!(app.view_state.current_view, View::WorkloadList);
    assert_eq!(app.view_state.workload_rows.len(), 2);
    assert_eq!(app.view_state.workload_rows[0].name, "podinfo");
    assert_eq!(app.view_state.selected_index, 0);

    // Back returns to the graph
    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(app.view_state.current_view, View::ResourceGraph);
}

/// Build an app on a graph whose resource group carries three encoded
/// inventory entries (the #245 drill-down entry point).
fn app_on_graph_with_resource_group() -> App {
    use crate::kube::inventory::InventoryEntry;
    use crate::trace::{NodeType, ResourceGraph};

    let mut app = create_test_app(false);
    add_resource(&mut app);

    let lines = [
        InventoryEntry {
            kind: "ConfigMap".to_string(),
            name: "podinfo-config".to_string(),
            namespace: "flux-system".to_string(),
            api_version: "v1".to_string(),
        },
        InventoryEntry {
            kind: "Namespace".to_string(),
            name: "podinfo".to_string(),
            namespace: String::new(),
            api_version: "v1".to_string(),
        },
        InventoryEntry {
            kind: "Service".to_string(),
            name: "podinfo".to_string(),
            namespace: "flux-system".to_string(),
            api_version: "v1".to_string(),
        },
    ]
    .iter()
    .map(InventoryEntry::to_graph_line)
    .collect::<Vec<_>>()
    .join("\n");

    let mut graph = ResourceGraph::new();
    graph.add_node(graph_node(
        "Kustomization",
        "my-kustomization",
        NodeType::Object,
    ));
    let mut group = graph_node("Resources", "Resources (3)", NodeType::ResourceGroup);
    group.description = Some(lines);
    graph.add_node(group);
    app.set_graph_result(graph);
    app.view_state.current_view = View::ResourceGraph;
    app.view_state.graph_focus_index = Some(1);
    app
}

#[test]
fn resource_group_enter_opens_inventory_list() {
    let mut app = app_on_graph_with_resource_group();

    app.handle_key(make_key(KeyCode::Enter));

    assert_eq!(app.view_state.current_view, View::InventoryList);
    assert_eq!(app.view_state.inventory_rows.len(), 3);
    // Each row carries the namespace and name the summary node hides.
    assert_eq!(app.view_state.inventory_rows[0].kind, "ConfigMap");
    assert_eq!(app.view_state.inventory_rows[0].namespace, "flux-system");
    assert_eq!(app.view_state.inventory_rows[0].name, "podinfo-config");
    // Cluster-scoped entries keep their empty namespace.
    assert_eq!(app.view_state.inventory_rows[1].namespace, "");
    assert_eq!(app.view_state.selected_index, 0);

    // j/k move the selection within the breakdown
    app.handle_key(make_key(KeyCode::Char('j')));
    assert_eq!(app.view_state.selected_index, 1);

    // Back returns to the graph
    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(app.view_state.current_view, View::ResourceGraph);
}

#[test]
fn opening_inventory_requests_object_statuses() {
    let mut app = app_on_graph_with_resource_group();
    app.handle_key(make_key(KeyCode::Enter));

    assert!(app.async_state.inventory_status.is_loading());
    assert_eq!(
        app.async_state.inventory_status.pending().map(Vec::len),
        Some(3)
    );

    // Leaving the inventory drops the status lookup.
    app.handle_key(make_key(KeyCode::Esc));
    assert!(!app.async_state.inventory_status.is_loading());
}

#[test]
fn inventory_enter_describes_native_object_and_back_returns() {
    let mut app = app_on_graph_with_resource_group();
    app.handle_key(make_key(KeyCode::Enter)); // graph → inventory
    app.handle_key(make_key(KeyCode::Char('j'))); // Namespace row

    app.handle_key(make_key(KeyCode::Enter));

    assert_eq!(app.view_state.current_view, View::ResourceDescribe);
    assert_eq!(
        app.async_state.describe.pending().cloned(),
        Some(ObjectRef::native("v1", "Namespace", "", "podinfo"))
    );
    assert!(app.selection_state.native_object.is_some());
    // Flux-only actions have no target on a native object.
    assert!(app.view_target().is_none());

    // y toggles to YAML for the same native object.
    app.handle_key(make_key(KeyCode::Char('y')));
    assert_eq!(app.view_state.current_view, View::ResourceYAML);
    assert_eq!(
        app.async_state
            .yaml
            .pending()
            .and_then(|t| t.api_version.clone()),
        Some("v1".to_string())
    );

    // Back returns to the inventory with the selection intact.
    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(app.view_state.current_view, View::InventoryList);
    assert_eq!(app.view_state.selected_index, 1);
    assert!(app.selection_state.native_object.is_none());
}

#[test]
fn event_for_unwatched_native_object_opens_describe() {
    let mut app = create_test_app(false);
    let event = crate::kube::events::KubeEventInfo::from_json(&serde_json::json!({
        "metadata": {"uid": "uid-native", "namespace": "apps"},
        "involvedObject": {
            "apiVersion": "apps/v1",
            "kind": "Deployment",
            "namespace": "apps",
            "name": "web"
        },
        "type": "Normal",
        "reason": "ScalingReplicaSet",
        "message": "Scaled up"
    }))
    .unwrap();
    app.kube_events.upsert(event);
    app.view_state.current_view = View::EventList;
    app.view_state.selected_index = 0;

    app.handle_key(make_key(KeyCode::Enter));

    assert_eq!(app.view_state.current_view, View::ResourceDescribe);
    assert_eq!(
        app.async_state.describe.pending().cloned(),
        Some(ObjectRef::native("apps/v1", "Deployment", "apps", "web"))
    );
    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(app.view_state.current_view, View::EventList);
}

#[test]
fn resource_group_without_rows_shows_hint() {
    use crate::trace::{NodeType, ResourceGraph};

    let mut app = create_test_app(false);
    let mut graph = ResourceGraph::new();
    graph.add_node(graph_node(
        "Kustomization",
        "my-kustomization",
        NodeType::Object,
    ));
    // An undescribed resource group has nothing to drill into.
    graph.add_node(graph_node(
        "Resources",
        "Resources (0)",
        NodeType::ResourceGroup,
    ));
    app.set_graph_result(graph);
    app.view_state.current_view = View::ResourceGraph;
    app.view_state.graph_focus_index = Some(1);

    app.handle_key(make_key(KeyCode::Enter));

    assert_eq!(app.view_state.current_view, View::ResourceGraph);
    assert!(app.ui_state.status_message.is_some());
}

#[test]
fn workload_group_without_rows_shows_hint() {
    let mut app = app_on_graph();
    app.view_state.graph_focus_index = Some(2); // undescribed workload group

    app.handle_key(make_key(KeyCode::Enter));

    assert_eq!(app.view_state.current_view, View::ResourceGraph);
    assert!(app.ui_state.status_message.is_some());
}

#[test]
fn workload_list_enter_requests_detail_and_back_chain_holds() {
    let mut app = app_on_graph_with_workloads();
    app.handle_key(make_key(KeyCode::Enter)); // -> WorkloadList
    app.handle_key(make_key(KeyCode::Char('j'))); // select redis
    app.handle_key(make_key(KeyCode::Enter)); // -> WorkloadDetail

    assert_eq!(app.view_state.current_view, View::WorkloadDetail);
    assert_eq!(
        app.async_state
            .workload
            .pending()
            .map(crate::watcher::ResourceKey::to_key_string)
            .as_deref(),
        Some("StatefulSet:flux-system:redis")
    );

    // Full back chain: detail -> list -> graph
    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(app.view_state.current_view, View::WorkloadList);
    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(app.view_state.current_view, View::ResourceGraph);
}

fn workload_data(pods: &[&str]) -> crate::kube::workloads::WorkloadData {
    crate::kube::workloads::WorkloadData {
        kind: "Deployment".to_string(),
        name: "podinfo".to_string(),
        namespace: "flux-system".to_string(),
        ready: Some(true),
        summary: Vec::new(),
        containers: Vec::new(),
        pods: pods
            .iter()
            .map(|name| crate::kube::workloads::PodRow {
                namespace: "apps".into(),
                name: name.to_string(),
                phase: "Running".to_string(),
                ready: "1/1".to_string(),
                restarts: 0,
                age: None,
                resources: Default::default(),
            })
            .collect(),
        events: Vec::new(),
        events_error: None,
        pod_selector: None,
        managed_by: None,
        api_version: Some("apps/v1".to_string()),
    }
}

#[test]
fn workload_logs_single_pod_streams_and_returns_to_detail() {
    let mut app = app_on_graph_with_workloads();
    app.view_state.current_view = View::WorkloadDetail;
    app.async_state
        .workload
        .set_result(workload_data(&["podinfo-abc"]));

    app.handle_key(make_key(KeyCode::Char('l')));

    assert_eq!(app.view_state.current_view, View::Logs);
    assert_eq!(
        app.back_target(),
        Some(View::WorkloadDetail),
        "Back from pod logs returns to the workload detail"
    );

    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(app.view_state.current_view, View::WorkloadDetail);
    assert!(app.logs.session.is_none(), "Esc stops the stream");
}

#[test]
fn workload_logs_multiple_pods_open_submenu() {
    let mut app = app_on_graph_with_workloads();
    app.view_state.current_view = View::WorkloadDetail;
    app.async_state
        .workload
        .set_result(workload_data(&["podinfo-abc", "podinfo-def"]));

    app.handle_key(make_key(KeyCode::Char('l')));

    let submenu = app
        .view_state
        .submenu_state
        .as_ref()
        .expect("multiple pods open a submenu");
    assert_eq!(submenu.command, "pod-logs");
    assert_eq!(submenu.items.len(), 2);
    assert_eq!(submenu.items[0].value, "flux-system/podinfo-abc");

    // Selecting a pod opens its log stream
    app.handle_key(make_key(KeyCode::Enter));
    assert_eq!(app.view_state.current_view, View::Logs);
    assert_eq!(app.back_target(), Some(View::WorkloadDetail));
}

fn footer_labels(app: &App) -> Vec<(&'static str, &'static str)> {
    app.footer_commands()
        .into_iter()
        .map(|c| (c.key, c.label))
        .collect()
}

#[test]
fn footer_follows_the_current_view() {
    let mut app = app_on_graph_with_workloads();

    // Resource views keep the full Flux set.
    app.view_state.current_view = View::ResourceList;
    assert!(footer_labels(&app).contains(&("r", "Resume")));

    // Workload detail advertises its own meaning of r and ^d.
    app.view_state.current_view = View::WorkloadDetail;
    let labels = footer_labels(&app);
    assert!(labels.contains(&("r", "Restart")));
    assert!(labels.contains(&("^d", "Delete pod")));
    assert!(!labels.contains(&("r", "Resume")));
    assert!(!labels.contains(&("s", "Suspend")));
}

#[test]
fn native_object_footer_offers_only_viewing_keys() {
    let mut app = app_on_graph_with_resource_group();
    app.handle_key(make_key(KeyCode::Enter)); // graph → inventory
    assert!(footer_labels(&app).contains(&("Enter/d", "Describe")));

    app.handle_key(make_key(KeyCode::Char('y'))); // native YAML
    let labels = footer_labels(&app);
    assert!(labels.contains(&("d", "Describe")));
    assert!(!labels.iter().any(|(_, label)| *label == "Suspend"));
}

#[tokio::test]
async fn c_in_logs_switches_container() {
    use crate::tui::app::logs::LogEvent;
    let mut app = create_test_app(false);
    app.open_pod_logs("apps", "web-abc");
    let (_, tx) = app.logs.dispatch().unwrap();
    tx.send(LogEvent::Containers {
        selected: "app".to_string(),
        available: vec!["app".to_string(), "istio-proxy".to_string()],
    })
    .unwrap();
    app.logs.drain();

    app.handle_key(make_key(KeyCode::Char('c')));
    let submenu = app.view_state.submenu_state.as_ref().expect("picker opens");
    assert_eq!(submenu.command, "log-container");
    assert_eq!(submenu.items[0].display_text, "app (current)");

    app.handle_key(make_key(KeyCode::Char('j')));
    app.handle_key(make_key(KeyCode::Enter));

    // A new stream is queued for the chosen container of the same pod.
    let (request, _) = app.logs.dispatch().expect("switch queues a stream");
    assert_eq!(request.pod, "web-abc");
    assert_eq!(request.container.as_deref(), Some("istio-proxy"));
    assert_eq!(app.view_state.current_view, View::Logs);
}

#[test]
fn workload_load_starts_metrics_once_and_back_stops_them() {
    let mut app = app_on_graph_with_workloads();
    app.view_state.current_view = View::WorkloadList;
    app.navigate_to(View::WorkloadDetail);
    let mut data = workload_data(&["podinfo-abc"]);
    data.pod_selector = Some("app=podinfo".to_string());

    app.on_workload_loaded(data.clone());
    let request = app.async_state.workload_metrics.pending().cloned().unwrap();
    assert_eq!(request.selector, "app=podinfo");
    assert_eq!(request.namespace, "flux-system");
    let (_, _tx) = app.async_state.workload_metrics.dispatch().unwrap();

    // A live refresh with the same selector keeps the running task (and
    // its CPU counters) instead of restarting it.
    app.on_workload_loaded(data);
    assert!(app.async_state.workload_metrics.pending().is_none());
    assert!(app.async_state.workload_metrics.key().is_some());

    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(app.view_state.current_view, View::WorkloadList);
    assert!(
        app.async_state.workload_metrics.key().is_none(),
        "stopped on leave"
    );
}

fn kind(group: &str, kind: &str, plural: &str) -> crate::models::kinds::KindSpec {
    crate::models::kinds::KindSpec::generic(
        crate::models::kinds::Gvk {
            group: group.into(),
            version: "v1".into(),
            kind: kind.into(),
        },
        crate::models::kinds::KindScope::Namespaced,
        plural.into(),
        vec![],
    )
}

fn with_rows(app: &mut App, rows: &[(&str, &str)]) {
    let columns = app
        .async_state
        .kind_list
        .key()
        .map(|r| r.spec.columns.clone())
        .unwrap_or_default();
    app.async_state
        .kind_list
        .set_result(crate::kube::kind_list::KindListSnapshot {
            columns,
            rows: rows
                .iter()
                .map(|(ns, name)| crate::kube::kind_list::KindRow {
                    labels: Default::default(),
                    annotations: Default::default(),
                    namespace: ns.to_string(),
                    name: name.to_string(),
                    health: crate::kube::object_status::ObjectHealth::Current,
                    message: String::new(),
                    cells: vec![],
                    created: None,
                    ownership: crate::kube::ownership::Ownership::Unmanaged,
                    resolved: None,
                    flux_probe: None,
                    orphan: None,
                })
                .collect(),
            total: rows.len(),
        });
}

#[test]
fn kind_lists_stack_history_and_esc_walks_back_home() {
    let mut app = create_test_app(false);
    app.view_state.current_view = View::ResourceList;

    app.open_kind_list(kind("apps", "Deployment", "deployments"));
    assert_eq!(app.view_state.current_view, View::KindList);
    let request = app.async_state.kind_list.pending().cloned().unwrap();
    assert_eq!(request.spec.gvk.kind, "Deployment");
    assert_eq!(
        request.namespace, app.namespace,
        "follows the current namespace"
    );

    app.open_kind_list(kind("", "Pod", "pods"));
    assert_eq!(
        app.view_state.nav_stack,
        [
            NavEntry::View(View::ResourceList),
            NavEntry::Kind(Box::new(crate::kube::kind_list::KindListRequest {
                spec: kind("apps", "Deployment", "deployments"),
                namespace: app.namespace.clone(),
                node: None
            }))
        ],
        "Flux, then deployments"
    );

    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(app.view_state.current_view, View::KindList);
    assert_eq!(
        app.async_state
            .kind_list
            .key()
            .map(|r| r.spec.gvk.kind.clone()),
        Some("Deployment".to_string())
    );

    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(app.view_state.current_view, View::ResourceList);
    assert!(
        app.async_state.kind_list.key().is_none(),
        "watch stopped at home"
    );
}

#[test]
fn flux_command_goes_home_from_any_depth() {
    let mut app = create_test_app(false);
    app.view_state.current_view = View::ResourceList;
    app.open_kind_list(kind("apps", "Deployment", "deployments"));
    app.open_kind_list(kind("", "Pod", "pods"));

    app.ui_state.command_buffer = "flux".to_string();
    app.execute_command();

    assert_eq!(app.view_state.current_view, View::ResourceList);
    assert!(app.view_state.nav_stack.is_empty());
    assert!(app.async_state.kind_list.key().is_none());
}

#[test]
fn d_on_a_kind_row_describes_it_and_back_returns_to_the_list() {
    let mut app = create_test_app(false);
    app.view_state.current_view = View::ResourceList;
    app.open_kind_list(kind("apps", "Deployment", "deployments"));
    with_rows(&mut app, &[("apps", "api"), ("apps", "web")]);

    app.handle_key(make_key(KeyCode::Char('j')));
    // `d` always describes (Enter opens the workload detail for
    // workload kinds — covered separately).
    app.handle_key(make_key(KeyCode::Char('d')));

    assert_eq!(app.view_state.current_view, View::ResourceDescribe);
    assert_eq!(
        app.async_state.describe.pending().cloned(),
        Some(ObjectRef::native("apps/v1", "Deployment", "apps", "web"))
    );
    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(app.view_state.current_view, View::KindList);
    assert_eq!(app.view_state.selected_index, 1);
}

#[test]
fn filter_narrows_kind_rows() {
    let mut app = create_test_app(false);
    app.open_kind_list(kind("apps", "Deployment", "deployments"));
    with_rows(
        &mut app,
        &[("apps", "api"), ("apps", "web"), ("ops", "webhook")],
    );
    app.view_state.filter = "web".to_string();
    let names: Vec<_> = app
        .filtered_kind_rows()
        .iter()
        .map(|r| r.name.clone())
        .collect();
    assert_eq!(names, ["web", "webhook"]);
}

#[test]
fn namespace_switch_restarts_the_kind_list() {
    let mut app = create_test_app(false);
    app.open_kind_list(kind("apps", "Deployment", "deployments"));
    app.switch_namespace(Some("ops".to_string()));
    let request = app.async_state.kind_list.pending().cloned().unwrap();
    assert_eq!(request.namespace.as_deref(), Some("ops"));
    assert_eq!(app.view_state.current_view, View::KindList);
}

#[test]
fn flux_aliases_still_filter_the_flux_list() {
    let mut app = create_test_app(false);
    app.open_kind_list(kind("apps", "Deployment", "deployments"));
    app.ui_state.command_buffer = "ks".to_string();
    app.execute_command();
    assert_eq!(app.view_state.current_view, View::ResourceList);
    assert_eq!(app.view_state.kind_filter.single(), Some("Kustomization"));
}

#[test]
fn native_resources_opt_out_keeps_flux_only() {
    let mut app = create_test_app(false);
    app.config.native_resources = false;
    app.view_state.current_view = View::ResourceList;
    app.open_kind_list(kind("apps", "Deployment", "deployments"));
    assert_eq!(app.view_state.current_view, View::ResourceList);
    assert!(
        app.ui_state
            .status_message
            .as_ref()
            .is_some_and(|(m, _)| m.contains(":native turns it on"))
    );
}

#[test]
fn unknown_kind_rechecks_discovery_at_most_every_30s() {
    let mut app = create_test_app(false);
    assert!(app.refresh_kind_discovery(), "first unknown kind re-checks");
    assert!(app.async_state.kind_discovery.is_loading());
    assert!(!app.refresh_kind_discovery(), "throttled while recent");

    app.config.native_resources = false;
    app.async_state.kind_discovery.clear();
    app.async_state.kind_discovery_at = None;
    assert!(!app.refresh_kind_discovery(), "never when opted out");
}

#[test]
fn edit_on_native_objects_explains_and_suggests_kubectl() {
    let mut app = create_test_app(false);
    app.view_state.current_view = View::ResourceList;
    app.open_kind_list(kind("metallb.io", "IPAddressPool", "ipaddresspools"));
    with_rows(&mut app, &[("metallb-system", "main-pool")]);

    app.handle_key(make_key(KeyCode::Char('e')));

    assert_eq!(app.view_state.current_view, View::KindList, "no edit view");
    let (message, is_error) = app.ui_state.status_message.clone().unwrap();
    assert!(is_error);
    assert!(
        message.contains("IPAddressPool can't be edited here"),
        "{message}"
    );
    assert!(message.contains("kubectl edit ipaddresspool.metallb.io/main-pool -n metallb-system"));
}

#[test]
fn edit_on_unwatched_flux_object_points_at_namespace_switch() {
    let target = ObjectRef::native(
        "kustomize.toolkit.fluxcd.io/v1",
        "Kustomization",
        "team-a",
        "apps",
    );
    assert_eq!(
        native_edit_message(&target),
        "Kustomization team-a/apps isn't in the watched namespace — :ns team-a to edit it"
    );
}

#[test]
fn live_updates_keep_the_cursor_on_the_same_object() {
    let mut app = create_test_app(false);
    app.open_kind_list(kind("apps", "Deployment", "deployments"));
    with_rows(&mut app, &[("apps", "api"), ("apps", "web")]);
    app.handle_key(make_key(KeyCode::Char('j'))); // on "web"

    // A new object sorts above the cursor.
    let row = |name: &str| crate::kube::kind_list::KindRow {
        labels: Default::default(),
        annotations: Default::default(),
        namespace: "apps".into(),
        name: name.into(),
        health: crate::kube::object_status::ObjectHealth::Current,
        message: String::new(),
        cells: vec![],
        created: None,
        ownership: crate::kube::ownership::Ownership::Unmanaged,
        resolved: None,
        flux_probe: None,
        orphan: None,
    };
    app.on_kind_list_snapshot(crate::kube::kind_list::KindListSnapshot {
        columns: vec![],
        rows: vec![row("aaa"), row("api"), row("web")],
        total: 3,
    });
    assert_eq!(app.view_state.selected_index, 2, "still on web");

    // The selected object disappears: clamp instead of pointing past the end.
    app.on_kind_list_snapshot(crate::kube::kind_list::KindListSnapshot {
        columns: vec![],
        rows: vec![row("aaa")],
        total: 1,
    });
    assert_eq!(app.view_state.selected_index, 0);
}

#[test]
fn esc_clears_an_applied_kind_filter_before_leaving() {
    let mut app = create_test_app(false);
    app.view_state.current_view = View::ResourceList;
    app.open_kind_list(kind("apps", "Deployment", "deployments"));
    with_rows(&mut app, &[("apps", "api"), ("apps", "web")]);

    app.handle_key(make_key(KeyCode::Char('/')));
    for c in "web".chars() {
        app.handle_key(make_key(KeyCode::Char(c)));
    }
    app.handle_key(make_key(KeyCode::Enter));
    assert_eq!(app.view_state.filter, "web");
    assert_eq!(app.filtered_kind_rows().len(), 1);

    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(
        app.view_state.current_view,
        View::KindList,
        "first Esc clears"
    );
    assert!(app.view_state.filter.is_empty());

    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(app.view_state.current_view, View::ResourceList);
}

#[test]
fn native_edit_message_handles_core_and_cluster_scoped_kinds() {
    let pod = ObjectRef::native("v1", "Pod", "apps", "web-1");
    assert!(native_edit_message(&pod).ends_with("kubectl edit pod/web-1 -n apps"));
    let node = ObjectRef::native("v1", "Node", "", "worker-1");
    assert!(native_edit_message(&node).ends_with("kubectl edit node/worker-1"));
}

#[test]
fn ns_picker_lists_every_namespace_with_flux_ones_first_and_marked() {
    let mut app = create_test_app(false);
    app.update_namespace_hotkeys(vec!["apps".into(), "infra".into()]);
    app.all_namespaces = vec![
        "zeta".into(),
        "apps".into(),
        "default".into(),
        "flux-system".into(),
        "infra".into(),
        "kube-system".into(),
    ];
    let options = app.namespace_picker_options();
    assert_eq!(
        options,
        [
            "all",
            "flux-system",
            "apps",
            "infra",
            "default",
            "kube-system",
            "zeta"
        ],
        "hotkeys/Flux namespaces first, the rest alphabetically, no duplicates"
    );

    app.ui_state.command_buffer = "ns".to_string();
    app.execute_command();
    let submenu = app.view_state.submenu_state.as_ref().unwrap();
    let apps = submenu.items.iter().find(|i| i.value == "apps").unwrap();
    assert!(
        apps.display_text.contains("flux"),
        "Flux namespaces are marked"
    );
    let zeta = submenu.items.iter().find(|i| i.value == "zeta").unwrap();
    assert_eq!(zeta.display_text, "zeta");
}

#[test]
fn ns_picker_is_unchanged_when_native_resources_are_off() {
    let mut app = create_test_app(false);
    app.config.native_resources = false;
    app.update_namespace_hotkeys(vec!["apps".into()]);
    app.request_namespace_list();
    assert!(
        !app.async_state.namespace_list.is_loading(),
        "no extra call"
    );
    assert_eq!(
        app.namespace_picker_options(),
        ["all", "flux-system", "apps"]
    );
}

#[test]
fn ns_picker_opened_before_the_list_arrives_fills_in_place() {
    // The reported bug: :deploy then :ns showed only the Flux namespaces
    // until the picker was reopened, because it was built before the
    // cluster-wide list arrived.
    let mut app = create_test_app(false);
    app.update_namespace_hotkeys(vec!["apps".into()]);
    app.ui_state.command_buffer = "ns".to_string();
    app.execute_command();
    let picker = app.view_state.submenu_state.as_ref().unwrap();
    assert!(picker.title.as_deref().unwrap().contains("loading"));
    let values = |app: &App| -> Vec<String> {
        let picker = app.view_state.submenu_state.as_ref().unwrap();
        picker.items.iter().map(|i| i.value.clone()).collect()
    };
    assert_eq!(values(&app), ["all", "flux-system", "apps"]);

    // Pick "apps" and type a filter while it loads.
    let picker = app.view_state.submenu_state.as_mut().unwrap();
    picker.selected_index = 2;
    picker.filter_mode = true;

    let _ = app.async_state.namespace_list.dispatch();
    let _ = app.async_state.namespace_list.try_recv();
    app.set_all_namespaces(vec![
        "apps".into(),
        "default".into(),
        "flux-system".into(),
        "kube-system".into(),
    ]);
    assert_eq!(
        values(&app),
        ["all", "flux-system", "apps", "default", "kube-system"],
        "the open picker now lists every namespace, Flux ones first"
    );
    let picker = app.view_state.submenu_state.as_ref().unwrap();
    assert_eq!(
        picker.selected_value().as_deref(),
        Some("apps"),
        "selection kept"
    );
    assert!(picker.filter_mode, "filter state kept");
    assert_eq!(picker.title.as_deref(), Some("Select Namespace"));
}

#[test]
fn ns_picker_marks_and_lifts_namespaces_seen_with_flux_resources() {
    let mut app = create_test_app(false);
    // Discovery at connect time only found flux-system...
    app.update_namespace_hotkeys(vec![]);
    app.all_namespaces = vec!["apps".into(), "default".into(), "flux-system".into()];
    // ...but the watchers have since seen a HelmRelease in "apps".
    add_helm_release(&mut app);
    assert_eq!(
        app.namespace_picker_options(),
        ["all", "flux-system", "apps", "default"]
    );
    let picker = app.build_namespace_picker().unwrap();
    let apps = picker.items.iter().find(|i| i.value == "apps").unwrap();
    assert!(apps.display_text.contains("flux"));
    let default = picker.items.iter().find(|i| i.value == "default").unwrap();
    assert_eq!(default.display_text, "default");
}

#[test]
fn ns_picker_puts_non_flux_hotkeys_after_flux_namespaces() {
    let mut app = create_test_app(false);
    app.config.namespace_hotkeys = vec!["all".into(), "scratch".into(), "apps".into()];
    app.update_namespace_hotkeys(vec!["apps".into()]);
    app.all_namespaces = vec!["apps".into(), "scratch".into(), "zeta".into()];
    assert_eq!(
        app.namespace_picker_options(),
        ["all", "apps", "scratch", "zeta"]
    );
}

#[test]
fn context_switch_rediscovers_flux_namespaces_and_hotkeys() {
    let mut app = create_test_app(false);
    app.update_namespace_hotkeys(vec!["old-apps".into(), "old-infra".into()]);
    app.all_namespaces = vec!["old-apps".into(), "old-infra".into(), "default".into()];

    app.complete_context_switch("other".into(), Some("flux-system".into()));
    assert_eq!(
        app.namespace_hotkeys(),
        ["all", "flux-system"],
        "the old cluster's hotkeys are gone at once"
    );
    assert!(app.flux_namespaces.is_empty());
    assert!(app.all_namespaces.is_empty());
    assert!(app.async_state.flux_namespace_discovery.is_loading());
    assert_eq!(app.namespace_picker_options(), ["all", "flux-system"]);

    // The new cluster's discovery lands while the picker is open.
    app.ui_state.command_buffer = "ns".to_string();
    app.execute_command();
    let _ = app.async_state.flux_namespace_discovery.dispatch();
    let _ = app.async_state.flux_namespace_discovery.try_recv();
    app.set_flux_namespaces(vec!["new-apps".into()]);
    assert_eq!(app.namespace_hotkeys(), ["all", "flux-system", "new-apps"]);
    let picker = app.view_state.submenu_state.as_ref().unwrap();
    let new_apps = picker.items.iter().find(|i| i.value == "new-apps").unwrap();
    assert!(new_apps.display_text.contains("flux"));
    assert!(!picker.items.iter().any(|i| i.value.starts_with("old-")));
}

#[test]
fn context_switch_with_configured_hotkeys_skips_rediscovery() {
    let mut app = create_test_app(false);
    app.config.namespace_hotkeys = vec!["all".into(), "team".into()];
    app.complete_context_switch("other".into(), None);
    assert_eq!(app.namespace_hotkeys(), ["all", "team"]);
    assert!(!app.async_state.flux_namespace_discovery.is_loading());
}

#[test]
fn context_switch_leaves_views_tied_to_the_old_cluster() {
    for (view, stays) in [
        (View::WorkloadDetail, false),
        (View::ResourceDescribe, false),
        (View::Logs, false),
        (View::EventList, false),
        (View::ResourceGraph, false),
        (View::KindList, false),
        (View::ResourceFavorites, true),
        (View::Pulse, true),
    ] {
        let mut app = create_test_app(false);
        app.view_state.current_view = view;
        app.selection_state.selected_resource_key = Some("Kustomization:flux-system:apps".into());
        app.selection_state.native_object = Some(ObjectRef::native("v1", "Pod", "a", "b"));
        app.complete_context_switch("other".into(), None);
        let expected = if stays { view } else { View::ResourceList };
        assert_eq!(app.view_state.current_view, expected, "{view:?}");
        assert!(app.selection_state.selected_resource_key.is_none());
        assert!(app.selection_state.native_object.is_none());
    }
}

#[test]
fn back_from_a_kind_row_keeps_the_live_list_and_cursor() {
    let mut app = create_test_app(false);
    open_list(
        &mut app,
        "apps",
        "Deployment",
        "deployments",
        &[("apps", "a"), ("apps", "b")],
    );
    app.view_state.selected_index = 1;

    app.handle_key(make_key(KeyCode::Char('d')));
    assert_eq!(app.view_state.current_view, View::ResourceDescribe);
    app.handle_key(make_key(KeyCode::Esc));

    assert_eq!(app.view_state.current_view, View::KindList);
    assert!(
        app.async_state.kind_list.result().is_some(),
        "not restarted: the snapshot is still there"
    );
    assert_eq!(app.view_state.selected_index, 1, "cursor kept");
}

#[test]
fn back_reopens_a_kind_list_left_behind_by_a_namespace_switch() {
    let mut app = create_test_app(false);
    open_list(
        &mut app,
        "apps",
        "Deployment",
        "deployments",
        &[("apps", "a")],
    );
    app.handle_key(make_key(KeyCode::Char('d')));
    app.switch_namespace(Some("other".to_string()));

    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(app.view_state.current_view, View::KindList);
    let request = app.async_state.kind_list.pending().cloned().unwrap();
    assert_eq!(request.namespace.as_deref(), Some("other"));
}

#[test]
fn list_logs_replace_the_fetched_workload_so_back_returns_to_the_list() {
    let mut app = app_on_graph_with_workloads();
    app.handle_key(make_key(KeyCode::Enter)); // workload list
    app.handle_key(make_key(KeyCode::Char('l')));
    assert_eq!(app.view_state.current_view, View::WorkloadDetail);

    app.on_workload_loaded(workload_data(&["podinfo-abc"]));
    assert_eq!(app.view_state.current_view, View::Logs);
    assert_eq!(app.back_target(), Some(View::WorkloadList));
    assert!(
        app.async_state.workload.result().is_none(),
        "detail released"
    );

    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(app.view_state.current_view, View::WorkloadList);
    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(app.view_state.current_view, View::ResourceGraph);
}

#[test]
fn top_level_commands_reset_history_to_the_flux_list() {
    let mut app = create_test_app(false);
    open_list(
        &mut app,
        "apps",
        "Deployment",
        "deployments",
        &[("apps", "a")],
    );
    app.handle_key(make_key(KeyCode::Char('d')));

    app.ui_state.command_buffer = "events".to_string();
    app.execute_command();
    assert_eq!(app.view_state.current_view, View::EventList);
    assert_eq!(
        app.view_state.nav_stack,
        [NavEntry::View(View::ResourceList)]
    );
    assert!(
        app.async_state.kind_list.key().is_none(),
        "kind list closed"
    );

    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(app.view_state.current_view, View::ResourceList);
}

#[test]
fn native_off_drops_kind_lists_from_the_back_history() {
    let mut app = create_test_app(false);
    open_list(
        &mut app,
        "apps",
        "Deployment",
        "deployments",
        &[("apps", "a")],
    );
    app.handle_key(make_key(KeyCode::Char('d')));

    app.ui_state.command_buffer = "native".to_string();
    app.execute_command();
    assert!(!app.config.native_resources);
    assert_eq!(app.view_state.current_view, View::ResourceList);
    assert!(app.view_state.nav_stack.is_empty());
}

#[test]
fn back_history_is_bounded() {
    let mut app = create_test_app(false);
    for i in 0..100 {
        app.view_state.current_view = if i % 2 == 0 {
            View::ResourceList
        } else {
            View::Pulse
        };
        app.push_current_view();
    }
    assert!(app.view_state.nav_stack.len() <= 32);
}

#[test]
fn late_async_results_dont_navigate_away_from_where_the_user_went() {
    let mut app = create_test_app(false);
    app.view_state.current_view = View::ResourceList;
    app.view_state.nav_stack = vec![NavEntry::View(View::ResourceFavorites)];

    app.back_from(View::ResourceGraph);
    assert_eq!(app.view_state.current_view, View::ResourceList);

    app.async_state.edit_pending = Some(ResourceKey::new("Kustomization", "a", "b").into());
    app.leave_edit();
    assert_eq!(app.view_state.current_view, View::ResourceList);
    assert!(app.async_state.edit_pending.is_none(), "edit state cleared");
    assert_eq!(app.view_state.nav_stack.len(), 1, "history untouched");
}

#[test]
fn edit_returns_to_the_exact_view_it_was_opened_from() {
    let mut app = create_test_app(false);
    add_resource(&mut app);
    app.view_state.current_view = View::ResourceList;
    app.handle_key(make_key(KeyCode::Char('y')));
    app.handle_key(make_key(KeyCode::Char('e')));
    assert_eq!(app.view_state.current_view, View::ResourceEdit);

    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(app.view_state.current_view, View::ResourceYAML);
    assert!(app.async_state.edit_pending.is_none());
    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(app.view_state.current_view, View::ResourceList);
}

fn trace_command(app: &mut App, cmd: &str) -> Option<TraceRequest> {
    app.async_state.trace.clear();
    app.ui_state.command_buffer = cmd.to_string();
    app.execute_command();
    app.async_state.trace.pending().cloned()
}

fn traces(kind: &str, namespace: &str, name: &str) -> Option<TraceRequest> {
    Some(ResourceKey::new(kind, namespace, name).into())
}

#[test]
fn trace_command_resolves_kinds_through_the_registry() {
    let mut app = create_test_app(false);
    app.namespace = Some("apps".into());
    assert_eq!(
        trace_command(&mut app, "trace ks/podinfo"),
        traces("Kustomization", "apps", "podinfo")
    );
    assert_eq!(
        trace_command(&mut app, "trace helmrelease/podinfo"),
        traces("HelmRelease", "apps", "podinfo")
    );
    // Exact kind names pass through (resolved when the trace runs).
    assert_eq!(
        trace_command(&mut app, "trace Deployment/web"),
        traces("Deployment", "apps", "web")
    );
    assert_eq!(trace_command(&mut app, "trace ks"), None, "usage");
    assert_eq!(trace_command(&mut app, "trace ks/a/b"), None, "usage");
}

#[test]
fn trace_aliases_for_kubernetes_kinds_need_native_resources() {
    let mut app = create_test_app(false);
    app.config.native_resources = false;
    assert_eq!(trace_command(&mut app, "trace deploy/web"), None);
    let (message, is_error) = app.ui_state.status_message.clone().unwrap();
    assert!(is_error && message.contains(":native"), "{message}");
    // The exact kind name still works without discovery.
    assert!(trace_command(&mut app, "trace Deployment/web").is_some());
}

fn open_list(app: &mut App, group: &str, kind_name: &str, plural: &str, rows: &[(&str, &str)]) {
    app.view_state.current_view = View::ResourceList;
    app.open_kind_list(kind(group, kind_name, plural));
    with_rows(app, rows);
}

fn footer_keys(app: &App) -> Vec<(&'static str, &'static str)> {
    app.footer_commands()
        .into_iter()
        .map(|c| (c.key, c.label))
        .collect()
}

#[test]
fn deploy_list_enter_opens_the_shared_workload_detail_and_back_returns() {
    let mut app = create_test_app(false);
    open_list(
        &mut app,
        "apps",
        "Deployment",
        "deployments",
        &[("apps", "web")],
    );

    app.handle_key(make_key(KeyCode::Enter));

    assert_eq!(app.view_state.current_view, View::WorkloadDetail);
    assert_eq!(
        app.async_state
            .workload
            .pending()
            .map(|k| k.to_key_string()),
        Some("Deployment:apps:web".to_string())
    );
    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(
        app.view_state.current_view,
        View::KindList,
        "back to :deploy, not the graph"
    );
    assert!(
        app.async_state.kind_list.key().is_some(),
        "list kept live meanwhile"
    );
}

#[test]
fn deploy_list_r_confirms_a_restart_like_the_workload_views() {
    let mut app = create_test_app(false);
    open_list(
        &mut app,
        "apps",
        "Deployment",
        "deployments",
        &[("apps", "web")],
    );
    assert!(footer_keys(&app).contains(&("r", "Restart")));

    app.handle_key(make_key(KeyCode::Char('r')));

    assert_eq!(
        pending_restart(&app),
        Some(("Deployment".into(), "apps".into(), "web".into()))
    );
}

#[test]
fn pod_list_offers_logs_and_delete_but_not_restart() {
    use crate::kube::workloads::ObjectAction;
    let mut app = create_test_app(false);
    open_list(&mut app, "", "Pod", "pods", &[("apps", "web-abc")]);
    let footer = footer_keys(&app);
    assert!(footer.contains(&("l", "Logs")));
    assert!(footer.contains(&("^d", "Delete pod")));
    assert!(!footer.iter().any(|(k, _)| *k == "r"));

    app.handle_key(make_ctrl_key(KeyCode::Char('d')));
    assert_eq!(
        pending_workload_action(&app),
        Some(ObjectAction::DeletePod {
            namespace: "apps".into(),
            name: "web-abc".into(),
        })
    );
    app.handle_key(make_key(KeyCode::Char('n'))); // cancel

    app.handle_key(make_key(KeyCode::Char('l')));
    assert_eq!(app.view_state.current_view, View::Logs);
    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(
        app.view_state.current_view,
        View::KindList,
        "logs return to :po"
    );
}

#[test]
fn kind_list_actions_respect_read_only() {
    let mut app = create_test_app(false);
    app.config.read_only = true;
    open_list(&mut app, "", "Pod", "pods", &[("apps", "web-abc")]);
    app.handle_key(make_ctrl_key(KeyCode::Char('d')));
    assert!(app.async_state.confirmation_pending.is_none());
}

#[test]
fn view_only_kinds_offer_no_actions() {
    let mut app = create_test_app(false);
    open_list(&mut app, "", "ConfigMap", "configmaps", &[("apps", "cfg")]);
    let footer = footer_keys(&app);
    assert!(!footer.iter().any(|(k, _)| ["r", "l", "^d"].contains(k)));
    app.handle_key(make_key(KeyCode::Char('r')));
    app.handle_key(make_ctrl_key(KeyCode::Char('d')));
    assert!(app.async_state.confirmation_pending.is_none());
    app.handle_key(make_key(KeyCode::Enter));
    assert_eq!(
        app.view_state.current_view,
        View::ResourceDescribe,
        "Enter describes"
    );
}

#[test]
fn namespace_hotkeys_follow_into_kind_lists() {
    let mut app = create_test_app(false);
    app.update_namespace_hotkeys(vec!["apps".into()]);
    open_list(&mut app, "apps", "Deployment", "deployments", &[]);
    app.handle_key(make_key(KeyCode::Char('2'))); // hotkeys: all, flux-system, apps
    assert_eq!(app.namespace.as_deref(), Some("apps"));
    let request = app.async_state.kind_list.pending().cloned().unwrap();
    assert_eq!(
        request.namespace.as_deref(),
        Some("apps"),
        "list restarted in the new namespace"
    );
}

#[test]
fn kind_typed_during_discovery_is_held_not_rejected() {
    let mut app = create_test_app(false);
    app.view_state.current_view = View::ResourceList;
    app.request_kind_discovery();
    assert!(app.async_state.kind_discovery.is_loading());

    app.ui_state.command_buffer = "zzznotakind".to_string();
    app.execute_command();

    assert_eq!(
        app.pending_kind_command.as_ref().map(|p| p.token.as_str()),
        Some("zzznotakind")
    );
    let (message, is_error) = app.ui_state.status_message.clone().unwrap();
    assert!(!is_error && message.contains("opens when ready"));

    // Discovery lands without it: now it's reported as unknown.
    app.on_kind_discovery_complete();
    assert!(app.pending_kind_command.is_none());
    assert!(
        app.ui_state
            .status_message
            .as_ref()
            .is_some_and(|(m, err)| *err && m.contains("Unknown command: 'zzznotakind'"))
    );
}

#[test]
fn native_resources_opt_out_blocks_flux_crd_discovery_everywhere() {
    let mut app = create_test_app(false);
    app.config.native_resources = false;
    app.config.discover_flux_resources = true;
    assert!(!app.config.flux_crd_discovery_enabled());

    // :discover can't turn it back on.
    app.ui_state.command_buffer = "discover".to_string();
    app.execute_command();
    assert!(app.config.discover_flux_resources, "flag untouched");
    assert!(!app.config.flux_crd_discovery_enabled());
    assert!(
        app.ui_state
            .status_message
            .as_ref()
            .is_some_and(|(m, err)| *err && m.contains("turn them on with :native"))
    );

    // Queued discovery events are ignored: no kind registered.
    let extra = crate::models::extra_kinds::ExtraKind {
        kind: "OptOutWidget".into(),
        group: "optout.example.com".into(),
        version: "v1".into(),
        plural: "optoutwidgets".into(),
        short_names: vec![],
    };
    app.apply_extra_kind_event(crate::watcher::WatchEvent::ExtraKindDiscovered(extra));
    assert!(
        crate::models::extra_kinds::global()
            .get("OptOutWidget")
            .is_none()
    );
}

#[test]
fn crd_discovery_events_apply_when_both_flags_are_on() {
    let mut app = create_test_app(false);
    app.config.native_resources = true;
    app.config.discover_flux_resources = true;
    let extra = crate::models::extra_kinds::ExtraKind {
        kind: "OptInWidget".into(),
        group: "optin.example.com".into(),
        version: "v1".into(),
        plural: "optinwidgets".into(),
        short_names: vec![],
    };
    app.apply_extra_kind_event(crate::watcher::WatchEvent::ExtraKindDiscovered(extra));
    assert!(
        crate::models::extra_kinds::global()
            .get("OptInWidget")
            .is_some()
    );
    app.apply_extra_kind_event(crate::watcher::WatchEvent::ExtraKindRemoved(
        "OptInWidget".into(),
    ));
    assert!(
        crate::models::extra_kinds::global()
            .get("OptInWidget")
            .is_none()
    );
}

#[test]
fn native_toggle_turns_the_preview_on_and_off_for_the_session() {
    let mut app = create_test_app(false);
    app.config.native_resources = false;
    app.view_state.current_view = View::ResourceList;

    app.ui_state.command_buffer = "native".to_string();
    app.execute_command();
    assert!(app.config.native_resources);
    assert!(
        app.async_state.kind_discovery.is_loading(),
        "discovers kinds"
    );
    assert!(
        app.async_state.namespace_list.is_loading(),
        "lists namespaces"
    );
    assert!(
        app.ui_state
            .status_message
            .as_ref()
            .is_some_and(|(m, err)| !err && m.contains("preview"))
    );

    app.open_kind_list(kind("apps", "Deployment", "deployments"));
    assert_eq!(app.view_state.current_view, View::KindList);

    app.ui_state.command_buffer = "native".to_string();
    app.execute_command();
    assert!(!app.config.native_resources);
    assert_eq!(
        app.view_state.current_view,
        View::ResourceList,
        "back to Flux"
    );
    assert!(
        app.async_state.kind_list.key().is_none(),
        "kind watch stopped"
    );
    assert!(!app.async_state.kind_discovery.is_loading());
}

#[test]
fn native_toggle_carries_flux_crd_discovery_with_it() {
    let mut app = create_test_app(false);
    app.config.native_resources = false;
    app.config.discover_flux_resources = true;
    assert!(!app.config.flux_crd_discovery_enabled());
    app.ui_state.command_buffer = "native".to_string();
    app.execute_command();
    assert!(app.config.flux_crd_discovery_enabled(), "both flags on now");
    app.ui_state.command_buffer = "native".to_string();
    app.execute_command();
    assert!(!app.config.flux_crd_discovery_enabled());
    assert!(
        app.config.discover_flux_resources,
        "the discovery preference is kept"
    );
}

#[test]
fn kind_commands_while_off_point_at_native() {
    let mut app = create_test_app(false);
    app.config.native_resources = false;
    for (command, expect) in [
        ("deploy", ":deploy is a Kubernetes kind"),
        ("ipaddresspools.metallb.io", "is a Kubernetes kind"),
        ("nosuchthing", ":native turns it on"),
    ] {
        app.ui_state.command_buffer = command.to_string();
        app.execute_command();
        let (message, _) = app.ui_state.status_message.clone().unwrap();
        assert!(message.contains(expect), "{command}: {message}");
        assert_eq!(app.view_state.current_view, View::ResourceList);
    }
}

/// The pending restart's (kind, namespace, name), checking it is the
/// action table's restart patch.
fn pending_restart(app: &App) -> Option<(String, String, String)> {
    match pending_workload_action(app)? {
        crate::kube::workloads::ObjectAction::Patch {
            target,
            verb,
            patch,
            ..
        } if verb == "Restart" => {
            assert!(
                patch
                    .pointer(
                        "/spec/template/metadata/annotations/kubectl.kubernetes.io~1restartedAt"
                    )
                    .is_some(),
                "restart patches the pod template: {patch}"
            );
            Some((target.kind, target.namespace, target.name))
        }
        _ => None,
    }
}

fn pending_workload_action(app: &App) -> Option<crate::kube::workloads::ObjectAction> {
    match app.async_state.confirmation_pending.as_ref()? {
        Confirmation::Object(action) => Some(action.clone()),
        Confirmation::Flux(_) | Confirmation::Edit(_) => None,
    }
}

fn open_workload_list(app: &mut App) {
    app.handle_key(make_key(KeyCode::Enter)); // graph → workload list
    assert_eq!(app.view_state.current_view, View::WorkloadList);
}

#[test]
fn r_in_workload_list_confirms_then_runs_restart() {
    let mut app = app_on_graph_with_workloads();
    open_workload_list(&mut app);

    app.handle_key(make_key(KeyCode::Char('r')));
    assert_eq!(
        pending_restart(&app),
        Some(("Deployment".into(), "flux-system".into(), "podinfo".into()))
    );
    let expected = pending_workload_action(&app).unwrap();
    assert!(
        app.confirmation_message()
            .is_some_and(|m| m.contains("Restart Deployment 'podinfo'"))
    );

    app.handle_key(make_key(KeyCode::Char('y')));
    assert!(app.async_state.confirmation_pending.is_none());
    assert_eq!(app.async_state.object_action.pending(), Some(&expected));
}

#[test]
fn restart_can_be_cancelled() {
    let mut app = app_on_graph_with_workloads();
    open_workload_list(&mut app);

    app.handle_key(make_key(KeyCode::Char('r')));
    app.handle_key(make_key(KeyCode::Char('n')));

    assert!(app.async_state.confirmation_pending.is_none());
    assert!(!app.async_state.object_action.is_loading());
    assert_eq!(app.view_state.current_view, View::WorkloadList);
}

#[test]
fn restart_is_blocked_in_read_only_mode() {
    let mut app = app_on_graph_with_workloads();
    app.config.read_only = true;
    open_workload_list(&mut app);

    app.handle_key(make_key(KeyCode::Char('r')));

    assert!(app.async_state.confirmation_pending.is_none());
    assert!(
        app.ui_state
            .status_message
            .as_ref()
            .is_some_and(|(_, is_error)| *is_error)
    );
}

#[test]
fn restart_rejects_cronjobs() {
    let mut app = app_on_graph_with_workloads();
    app.view_state.current_view = View::WorkloadDetail;
    let mut data = workload_data(&[]);
    data.kind = "CronJob".to_string();
    app.async_state.workload.set_result(data);

    app.handle_key(make_key(KeyCode::Char('r')));

    assert!(app.async_state.confirmation_pending.is_none());
}

#[test]
fn ctrl_d_in_workload_detail_deletes_the_only_pod() {
    use crate::kube::workloads::ObjectAction;
    let mut app = app_on_graph_with_workloads();
    app.view_state.current_view = View::WorkloadDetail;
    app.async_state
        .workload
        .set_result(workload_data(&["podinfo-abc"]));

    app.handle_key(make_ctrl_key(KeyCode::Char('d')));

    assert_eq!(
        pending_workload_action(&app),
        Some(ObjectAction::DeletePod {
            namespace: "flux-system".into(),
            name: "podinfo-abc".into(),
        })
    );
}

#[test]
fn ctrl_d_with_several_pods_picks_one_then_confirms() {
    use crate::kube::workloads::ObjectAction;
    let mut app = app_on_graph_with_workloads();
    app.view_state.current_view = View::WorkloadDetail;
    app.async_state
        .workload
        .set_result(workload_data(&["podinfo-abc", "podinfo-def"]));

    app.handle_key(make_ctrl_key(KeyCode::Char('d')));
    let submenu = app
        .view_state
        .submenu_state
        .as_ref()
        .expect("several pods open a picker");
    assert_eq!(submenu.command, "pod-delete");
    assert!(app.async_state.confirmation_pending.is_none());

    app.handle_key(make_key(KeyCode::Char('j')));
    app.handle_key(make_key(KeyCode::Enter));

    assert_eq!(
        pending_workload_action(&app),
        Some(ObjectAction::DeletePod {
            namespace: "flux-system".into(),
            name: "podinfo-def".into(),
        })
    );
}

#[test]
fn l_from_workload_list_continues_into_pod_logs_on_load() {
    let mut app = app_on_graph_with_workloads();
    app.handle_key(make_key(KeyCode::Enter)); // -> WorkloadList

    app.handle_key(make_key(KeyCode::Char('l')));
    assert_eq!(app.view_state.current_view, View::WorkloadDetail);
    assert!(app.logs_after_workload_load, "auto-logs intent recorded");
    assert!(app.async_state.workload.pending().is_some());

    // Simulate the fetch completing (what the main loop does)
    let _ = app.async_state.workload.dispatch();
    app.on_workload_loaded(workload_data(&["podinfo-abc"]));

    assert_eq!(
        app.view_state.current_view,
        View::Logs,
        "single-pod workload streams immediately after loading"
    );
    assert!(!app.logs_after_workload_load, "intent consumed");

    // Back returns to where `l` was pressed — the workload LIST
    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(app.view_state.current_view, View::WorkloadList);
}

#[test]
fn plain_enter_does_not_auto_open_logs_on_load() {
    let mut app = app_on_graph_with_workloads();
    app.handle_key(make_key(KeyCode::Enter)); // -> WorkloadList
    app.handle_key(make_key(KeyCode::Enter)); // -> WorkloadDetail (plain)

    let _ = app.async_state.workload.dispatch();
    app.on_workload_loaded(workload_data(&["podinfo-abc"]));

    assert_eq!(
        app.view_state.current_view,
        View::WorkloadDetail,
        "Enter shows the detail; it must not jump into logs"
    );
}

#[test]
fn ns_command_without_arg_opens_picker_and_selects() {
    let mut app = create_test_app(false);
    // Default hotkeys (no config, no discovery) are ["all", "flux-system"].
    app.ui_state.command_buffer = "ns".to_string();
    app.execute_command();

    let submenu = app
        .view_state
        .submenu_state
        .as_ref()
        .expect(":ns with no argument opens the namespace picker");
    assert_eq!(submenu.command, "ns");
    assert_eq!(submenu.items[0].value, "all");
    assert!(
        submenu.items.iter().any(|i| i.value == "flux-system"),
        "picker offers the discovered/hotkey namespaces"
    );

    // Selecting a namespace switches to it and closes the submenu.
    app.handle_key(make_key(KeyCode::Char('j'))); // -> flux-system
    app.handle_key(make_key(KeyCode::Enter));
    assert!(app.view_state.submenu_state.is_none());
    assert_eq!(app.namespace, Some("flux-system".to_string()));
}

#[test]
fn ns_command_with_arg_switches_directly_without_picker() {
    let mut app = create_test_app(false);
    app.ui_state.command_buffer = "ns kube-system".to_string();
    app.execute_command();

    assert!(
        app.view_state.submenu_state.is_none(),
        ":ns <name> switches directly, no picker"
    );
    assert_eq!(app.namespace, Some("kube-system".to_string()));

    // `:ns all` returns to the cluster-wide scope.
    app.ui_state.command_buffer = "ns all".to_string();
    app.execute_command();
    assert_eq!(app.namespace, None);
}

#[test]
fn forbidden_watcher_state_tracks_and_clears() {
    let mut app = create_test_app(false);
    assert!(app.forbidden_watchers.is_empty());

    app.watch_forbidden("HelmRelease".to_string());
    assert!(!app.forbidden_watchers.is_empty());
    assert!(app.forbidden_watchers.contains("HelmRelease"));

    // A recovered watch for the same kind clears the restriction.
    app.watch_recovered("HelmRelease");
    assert!(app.forbidden_watchers.is_empty());

    // Marking forbidden also drops any prior degraded flag for that kind.
    app.watch_degraded("HelmRelease".to_string());
    app.watch_forbidden("HelmRelease".to_string());
    assert!(!app.degraded_watchers.contains("HelmRelease"));
    assert!(app.forbidden_watchers.contains("HelmRelease"));
}

#[test]
fn access_notice_is_contextual_and_respects_config() {
    let mut app = create_test_app(false);
    // Nothing restricted -> no notice.
    assert_eq!(app.access_notice(), None);

    app.watch_forbidden("HelmRelease".to_string());

    // Unified list (no selected type) -> summary mentioning the kind.
    app.view_state.kind_filter = KindFilter::all();
    let notice = app.access_notice().expect("unified notice");
    assert!(
        notice.contains("HelmRelease"),
        "notice names the kind: {notice}"
    );

    // Selected the restricted kind -> specific notice.
    app.view_state.kind_filter = KindFilter::kind("HelmRelease");
    assert!(app.access_notice().unwrap().contains("HelmRelease"));

    // Selected a DIFFERENT, non-restricted kind -> no false alarm.
    app.view_state.kind_filter = KindFilter::kind("Kustomization");
    assert_eq!(app.access_notice(), None);

    // Config off -> silent, even when restricted and viewing the kind.
    app.view_state.kind_filter = KindFilter::kind("HelmRelease");
    app.config.ui.rbac_warnings = false;
    assert_eq!(app.access_notice(), None);
}

#[test]
fn switching_namespace_clears_forbidden_state() {
    let mut app = create_test_app(false);
    app.watch_forbidden("HelmRelease".to_string());
    assert!(!app.forbidden_watchers.is_empty());

    // A namespace switch restarts watchers, so stale RBAC state must clear.
    app.ui_state.command_buffer = "ns kube-system".to_string();
    app.execute_command();
    assert!(app.forbidden_watchers.is_empty());
}

#[test]
fn submenu_filter_follows_resource_filter_convention() {
    let mut app = create_test_app(false);
    add_controller_pod(&mut app, "source-controller-abc");
    add_controller_pod(&mut app, "helm-controller-def");
    app.ui_state.command_buffer = "logs".to_string();
    app.execute_command();

    // Keys don't filter until `/` enters filter mode
    app.handle_key(make_key(KeyCode::Char('x')));
    let submenu = app.view_state.submenu_state.as_ref().unwrap();
    assert!(
        submenu.filter.is_empty(),
        "typing without / must not filter"
    );
    assert!(!submenu.filter_mode);

    // `/` enters filter mode; typing narrows; Enter applies (keeps filter)
    app.handle_key(make_key(KeyCode::Char('/')));
    assert!(app.view_state.submenu_state.as_ref().unwrap().filter_mode);
    app.handle_key(make_key(KeyCode::Char('h')));
    let submenu = app.view_state.submenu_state.as_ref().unwrap();
    assert_eq!(submenu.filter, "h");
    assert_eq!(submenu.filtered_items().len(), 1);
    app.handle_key(make_key(KeyCode::Enter));
    let submenu = app.view_state.submenu_state.as_ref().unwrap();
    assert!(!submenu.filter_mode, "Enter applies the filter");
    assert_eq!(submenu.filter, "h", "filter survives applying");

    // Enter now selects the filtered item (streams its logs)
    app.handle_key(make_key(KeyCode::Enter));
    assert_eq!(app.view_state.current_view, View::Logs);
    let (request, _tx) = app.logs.dispatch().expect("log stream queued");
    assert_eq!(request.pod, "helm-controller-def");
}

#[test]
fn esc_in_submenu_filter_mode_cancels_like_resource_filter() {
    let mut app = create_test_app(false);
    add_controller_pod(&mut app, "source-controller-abc");
    app.ui_state.command_buffer = "logs".to_string();
    app.execute_command();

    app.handle_key(make_key(KeyCode::Char('/')));
    app.handle_key(make_key(KeyCode::Char('z')));
    // Esc exits filter mode and clears the filter — submenu stays open
    app.handle_key(make_key(KeyCode::Esc));
    let submenu = app.view_state.submenu_state.as_ref().unwrap();
    assert!(!submenu.filter_mode);
    assert!(submenu.filter.is_empty());
    assert_eq!(submenu.filtered_items().len(), 1);

    // A second Esc closes the submenu
    app.handle_key(make_key(KeyCode::Esc));
    assert!(app.view_state.submenu_state.is_none());
}

#[test]
fn colon_in_submenu_opens_command_mode() {
    let mut app = create_test_app(false);
    add_controller_pod(&mut app, "source-controller-abc");
    app.ui_state.command_buffer = "logs".to_string();
    app.execute_command();
    assert!(app.view_state.submenu_state.is_some());

    app.handle_key(make_key(KeyCode::Char(':')));

    assert!(app.view_state.submenu_state.is_none(), "submenu closes");
    assert!(app.ui_state.command_mode, "command mode opens");
}

#[test]
fn pulse_command_opens_dashboard_and_esc_returns() {
    let mut app = create_test_app(false);
    add_resource(&mut app);

    app.ui_state.command_buffer = "pulse".to_string();
    let result = app.execute_command();

    assert_eq!(result, None);
    assert_eq!(app.view_state.current_view, View::Pulse);

    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(app.view_state.current_view, View::ResourceList);
}

/// The discovered-kind registry is process-global, and `:discover` off
/// clears it wholesale, so the tests that register kinds must not run
/// concurrently with each other.
static REGISTRY_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn lock_registry() -> std::sync::MutexGuard<'static, ()> {
    REGISTRY_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// #245: `:discover` flips the setting for the session and, when turning
/// discovery off, takes the discovered kinds and their resources with it.
#[test]
fn discover_command_toggles_discovery_and_purges_kinds() {
    use crate::models::extra_kinds::{ExtraKind, global};

    let _guard = lock_registry();
    let mut app = create_test_app(false);
    assert!(!app.config.discover_flux_resources);

    app.ui_state.command_buffer = "discover".to_string();
    app.execute_command();
    assert!(
        app.config.discover_flux_resources,
        "first :discover enables"
    );

    // A kind the discovery watcher would have registered, plus one of its
    // resources in the list state and the type filter pointing at it.
    global().insert(ExtraKind {
        kind: "DiscoverToggleTest".to_string(),
        group: "example.com".to_string(),
        version: "v1".to_string(),
        plural: "discovertoggletests".to_string(),
        short_names: vec![],
    });
    let key =
        crate::watcher::ResourceKey::new("DiscoverToggleTest", "default", "widget").to_key_string();
    app.state.upsert(
        key.clone(),
        ResourceInfo {
            api_group: None,
            native_health: None,
            managed_by: None,
            name: "widget".to_string(),
            namespace: "default".to_string(),
            resource_type: "DiscoverToggleTest".to_string(),
            age: None,
            suspended: None,
            ready: Some(true),
            message: None,
            revision: None,
            labels: HashMap::new(),
            annotations: HashMap::new(),
            last_reconciled: None,
            reconciliation_history: vec![],
        },
    );
    app.view_state.kind_filter = KindFilter::kind("DiscoverToggleTest");

    app.ui_state.command_buffer = "discovery".to_string();
    app.execute_command();

    assert!(
        !app.config.discover_flux_resources,
        "second :discover disables"
    );
    assert!(global().is_empty(), "discovered kinds are deregistered");
    assert!(
        app.state.get(&key).is_none(),
        "discovered resources are purged from the list"
    );
    assert!(
        app.view_state.kind_filter.is_all(),
        "a filter on a gone kind is cleared"
    );
}

/// #197: without discovery, unknown kinds stay unknown (zero impact);
/// once a kind is registered, its CRD-derived aliases resolve like
/// built-in resource commands. Uses a unique kind name because the
/// registry is process-global.
#[test]
fn discovered_kind_commands_resolve_only_when_registered() {
    use crate::models::extra_kinds::{ExtraKind, global};

    let _guard = lock_registry();
    let mut app = create_test_app(false);

    // Zero impact: unregistered kind is an unknown command
    app.ui_state.command_buffer = "zephyrtest".to_string();
    app.execute_command();
    assert!(app.view_state.kind_filter.is_all());
    assert!(
        app.ui_state
            .status_message
            .as_ref()
            .is_some_and(|(msg, is_err)| *is_err && msg.contains("Unknown command"))
    );

    global().insert(ExtraKind {
        kind: "ZephyrTest".to_string(),
        group: "example.com".to_string(),
        version: "v1".to_string(),
        plural: "zephyrtests".to_string(),
        short_names: vec!["zt9".to_string()],
    });

    // Kind, plural, and short name now resolve to the type filter
    for token in ["zephyrtest", "zephyrtests", "zt9"] {
        app.view_state.kind_filter = KindFilter::all();
        app.ui_state.command_buffer = token.to_string();
        app.execute_command();
        assert_eq!(
            app.view_state.kind_filter.single(),
            Some("ZephyrTest"),
            "{token} should resolve"
        );
    }

    // Autocomplete offers the discovered aliases
    let matches = crate::tui::commands::find_matching_commands("zephyr");
    assert!(matches.contains(&"zephyrtest".to_string()));
    assert!(matches.contains(&"zephyrtests".to_string()));

    // GVK resolution works for read-only fetches (y/d)
    let resource = crate::kube::api::api_resource_for_kind("ZephyrTest").unwrap();
    assert_eq!(
        (resource.api_version.as_str(), resource.plural.as_str()),
        ("example.com/v1", "zephyrtests")
    );

    // Discovered kinds stay view-only: no operation considers them valid
    let registry = crate::tui::OperationRegistry::new();
    for key in ['s', 'r', 'R', 'W'] {
        if let Some(op) = registry.get_by_keybinding(key) {
            assert!(
                !op.is_valid_for("ZephyrTest"),
                "operation '{key}' must not apply to discovered kinds"
            );
        }
    }

    // Cleanup the process-global registry
    global().remove("ZephyrTest");
    assert!(
        crate::kube::api::api_resource_for_kind("ZephyrTest").is_err(),
        "removal restores the unknown-kind error"
    );
}

#[test]
fn submenu_table_covers_every_popup() {
    use crate::tui::commands::submenu_ids;
    let table: Vec<&str> = super::submenus::SUBMENU_TABLE
        .iter()
        .map(|(id, _)| *id)
        .collect();
    for id in submenu_ids::ALL {
        assert!(table.contains(id), "popup {id} has no selection handler");
    }
    assert_eq!(
        table.len(),
        submenu_ids::ALL.len(),
        "no duplicate or unknown ids"
    );
}

#[test]
fn namespace_popup_selection_goes_through_the_table() {
    let mut app = create_test_app(false);
    app.update_namespace_hotkeys(vec!["apps".into()]);
    app.ui_state.command_buffer = "ns".to_string();
    app.execute_command();
    // all, flux-system, apps → select "apps"
    app.handle_key(make_key(KeyCode::Char('j')));
    app.handle_key(make_key(KeyCode::Char('j')));
    app.handle_key(make_key(KeyCode::Enter));
    assert!(app.view_state.submenu_state.is_none());
    assert_eq!(app.namespace().as_deref(), Some("apps"));
}

/// Apps in every footer context: each view, a native object, and kind lists
/// of kinds with different capabilities.
fn footer_contexts() -> Vec<(String, App)> {
    let mut contexts = Vec::new();
    for view in [
        View::ResourceList,
        View::ResourceFavorites,
        View::ResourceDetail,
        View::ResourceDescribe,
        View::ResourceYAML,
        View::ResourceTrace,
        View::ResourceGraph,
        View::ResourceHistory,
        View::ResourceEdit,
        View::HelmValues,
        View::EventList,
        View::Logs,
        View::WorkloadList,
        View::WorkloadDetail,
        View::InventoryList,
        View::Pulse,
        View::Help,
    ] {
        let mut app = create_test_app(false);
        app.view_state.current_view = view;
        contexts.push((format!("{view:?}"), app));
    }
    let mut native = create_test_app(false);
    native.view_state.current_view = View::ResourceYAML;
    native.selection_state.native_object = Some(ObjectRef::native("v1", "Pod", "a", "b"));
    contexts.push(("native YAML".into(), native));
    for (group, kind_name, plural) in [
        ("apps", "Deployment", "deployments"),
        ("", "Pod", "pods"),
        ("", "ConfigMap", "configmaps"),
    ] {
        let mut app = create_test_app(false);
        open_list(&mut app, group, kind_name, plural, &[("apps", "x")]);
        contexts.push((format!(":{plural}"), app));
    }
    contexts
}

#[test]
fn every_footer_hint_runs_the_action_it_advertises() {
    use super::actions::{FooterItem, action};
    for (context, app) in footer_contexts() {
        for item in app.footer_layout() {
            let id = match item {
                FooterItem::Action(id) | FooterItem::Relabel(id, _) => *id,
                FooterItem::Command(..) => continue,
            };
            let advertised = action(id);
            assert!(advertised.footer.is_some(), "{id:?} has no footer hint");
            if !(advertised.when)(&app) {
                continue; // filtered out of this footer
            }
            for key in advertised.keys {
                let event = KeyEvent::new(
                    key.code,
                    if key.ctrl {
                        crossterm::event::KeyModifiers::CONTROL
                    } else {
                        crossterm::event::KeyModifiers::NONE
                    },
                );
                let runs = app.action_for(&event).map(|a| a.id);
                assert_eq!(
                    runs,
                    Some(id),
                    "{context}: footer shows {id:?} for {:?} but the key runs {runs:?}",
                    key.code
                );
            }
        }
    }
}

#[test]
fn footers_hide_keys_that_do_nothing_in_the_view() {
    let mut app = create_test_app(false);
    app.view_state.current_view = View::ResourceList;
    let list = footer_keys(&app);
    assert!(list.contains(&("Enter", "Details")));
    assert!(list.contains(&("N/A/T/S", "Sort")));

    // YAML of a Flux resource: operations still apply, list-only keys don't.
    app.view_state.current_view = View::ResourceYAML;
    let yaml = footer_keys(&app);
    assert!(yaml.contains(&("s", "Suspend")));
    assert!(!yaml.contains(&("Enter", "Details")));
    assert!(!yaml.contains(&("N/A/T/S", "Sort")));
    assert!(!yaml.contains(&("f", "Favorite")));
}

#[test]
fn flux_list_footer_is_the_full_layout() {
    // The snapshot-tested hint list and the live footer agree in the list.
    let mut app = create_test_app(false);
    app.view_state.current_view = View::ResourceList;
    let live: Vec<_> = app
        .footer_commands()
        .into_iter()
        .map(|c| (c.key, c.label))
        .collect();
    let canonical: Vec<_> = crate::tui::keybindings::get_navigation_commands()
        .into_iter()
        .map(|c| (c.key, c.label))
        .collect();
    assert_eq!(live, canonical);
}

#[test]
fn footer_command_hints_are_real_commands() {
    use super::actions::{FooterItem, view_layout};
    for view in [View::KindList, View::ResourceList, View::Logs] {
        for item in view_layout(view) {
            if let FooterItem::Command(command, _) = item {
                let cmd = command.trim_start_matches(':');
                assert!(
                    super::command_mode::COMMAND_TABLE
                        .iter()
                        .any(|spec| (spec.matches)(cmd)),
                    "{command} isn't a table command"
                );
            }
        }
    }
}

#[test]
fn help_is_generated_from_the_tables() {
    use super::actions::{ACTIONS, HelpColumn, help_lines};
    let resource = help_lines(HelpColumn::Resource);
    for key in ["<s>", "<R>", "<y>", "<e>", "<Ctrl+d>", "<t>"] {
        assert!(
            resource.iter().any(|(k, _)| *k == key),
            "{key} missing from help"
        );
    }
    // Every action that has help lands in exactly one column.
    let total: usize = [
        HelpColumn::Resource,
        HelpColumn::General,
        HelpColumn::Navigation,
    ]
    .iter()
    .map(|c| help_lines(*c).len())
    .sum();
    assert_eq!(total, ACTIONS.iter().filter(|a| a.help.is_some()).count());

    let commands = super::command_mode::command_help();
    for spec in super::command_mode::COMMAND_TABLE {
        assert!(!spec.help.is_empty(), "a table command has no help");
        for line in spec.help {
            assert!(commands.contains(line));
        }
    }
    assert!(commands.contains(&(":q", "Quit application")));
}

#[test]
fn operation_keys_keep_the_status_line_they_set() {
    let mut app = create_test_app(true); // read-only: `s` reports why it can't
    add_resource(&mut app);
    app.view_state.current_view = View::ResourceList;
    app.handle_key(make_key(KeyCode::Char('s')));
    let (message, is_error) = app.ui_state.status_message.clone().unwrap();
    assert!(is_error, "{message}");
    // A second operation key doesn't clear it before setting its own.
    app.handle_key(make_key(KeyCode::Char('s')));
    assert!(app.ui_state.status_message.is_some());
    // A navigation key does.
    app.handle_key(make_key(KeyCode::Char('j')));
    assert!(app.ui_state.status_message.is_none());
}

#[test]
fn control_modified_letters_dont_trigger_plain_actions() {
    let mut app = create_test_app(false);
    add_resource(&mut app);
    app.view_state.current_view = View::ResourceList;
    app.handle_key(make_ctrl_key(KeyCode::Char('y')));
    assert_eq!(app.view_state.current_view, View::ResourceList);
    app.handle_key(make_key(KeyCode::Char('y')));
    assert_eq!(app.view_state.current_view, View::ResourceYAML);
}

#[test]
fn workload_list_watches_its_workloads_live() {
    use crate::kube::object_status::{ObjectHealth, ObjectStatus};
    let mut app = app_on_graph_with_workloads();
    app.handle_key(make_key(KeyCode::Enter)); // workload group → list
    assert_eq!(app.view_state.current_view, View::WorkloadList);
    let watched = app.async_state.inventory_status.pending().cloned().unwrap();
    assert_eq!(watched.len(), 2);
    assert_eq!(watched[0].kind, "Deployment");
    assert_eq!(watched[0].api_version, "apps/v1");

    // A live update replaces the graph's snapshot (e.g. after a restart).
    app.async_state.inventory_status.set_result(vec![
        ObjectStatus::new(ObjectHealth::InProgress, "Ready: 0/1"),
        ObjectStatus::new(ObjectHealth::Current, "Replicas: 1/1"),
    ]);
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 8)).unwrap();
    terminal
        .draw(|f| {
            crate::tui::views::render_workload_list(
                f,
                f.area(),
                &app.view_state.workload_rows,
                app.async_state.inventory_status.result().map(Vec::as_slice),
                0,
                &mut 0,
                &app.theme,
            )
        })
        .unwrap();
    let out: String = terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|c| c.symbol())
        .collect();
    assert!(out.contains("Ready: 0/1"), "{out}");

    // Back to the graph stops the watch.
    app.handle_key(make_key(KeyCode::Esc));
    assert!(app.async_state.inventory_status.key().is_none());
}

#[test]
fn workload_graph_lines_round_trip_and_stay_backward_compatible() {
    use crate::kube::workloads::WorkloadRef;
    let row = WorkloadRef {
        kind: "StatefulSet".into(),
        name: "db".into(),
        namespace: "data".into(),
        indicator: "●".into(),
        status: "Replicas: 1/1".into(),
        api_version: "apps/v1".into(),
    };
    assert_eq!(
        WorkloadRef::parse_graph_line(&row.to_graph_line()),
        Some(row)
    );
    let old = WorkloadRef::parse_graph_line("Deployment|web|apps|●|Replicas: 1/1").unwrap();
    assert_eq!(old.api_version, "apps/v1");
    assert_eq!(old.status, "Replicas: 1/1");
}

#[test]
fn help_overlay_scrolls_to_reach_everything() {
    let mut app = create_test_app(false);
    app.view_state.current_view = View::ResourceList;
    app.handle_key(make_key(KeyCode::Char('?')));
    assert!(app.ui_state.show_help);
    assert_eq!(app.ui_state.help_scroll, 0);

    // j/k scroll the overlay, not the list underneath.
    app.handle_key(make_key(KeyCode::Char('j')));
    app.handle_key(make_key(KeyCode::Char('j')));
    assert_eq!(app.ui_state.help_scroll, 2);
    assert_eq!(app.view_state.selected_index, 0);
    app.handle_key(make_key(KeyCode::Char('k')));
    assert_eq!(app.ui_state.help_scroll, 1);

    // G jumps to the end; rendering clamps it so the last command shows.
    app.handle_key(make_key(KeyCode::Char('G')));
    let render = |scroll: &mut usize| -> String {
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 15)).unwrap();
        terminal
            .draw(|f| {
                crate::tui::views::render_help(f, f.area(), &Theme::default(), &[], &[], scroll)
            })
            .unwrap();
        terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect()
    };
    let mut top = 0;
    assert!(
        !render(&mut top).contains(":q "),
        "too short to show it all"
    );
    let bottom = render(&mut app.ui_state.help_scroll);
    assert!(bottom.contains(":q "), "the last line is reachable");
    assert!(app.ui_state.help_scroll < usize::MAX, "clamped");

    // ? closes; reopening starts at the top.
    app.handle_key(make_key(KeyCode::Char('?')));
    assert!(!app.ui_state.show_help);
    app.handle_key(make_key(KeyCode::Char('?')));
    assert_eq!(app.ui_state.help_scroll, 0);
    app.handle_key(make_key(KeyCode::Esc));
    assert!(!app.ui_state.show_help);
}

/// A kind list of a patchable kind (as discovery would build it).
fn open_editable_list(app: &mut App, group: &str, kind_name: &str, plural: &str) {
    app.view_state.current_view = View::ResourceList;
    app.open_kind_list(kind(group, kind_name, plural).with_patch_verb(true));
    with_rows(app, &[("apps", "web")]);
}

fn preflight(manager: crate::kube::ownership::ManagerLookup) -> super::state::EditPreflight {
    super::state::EditPreflight {
        object: serde_json::json!({"apiVersion": "v1", "kind": "ConfigMap",
            "metadata": {"name": "web", "namespace": "apps"}}),
        manager,
        manager_suspended: None,
    }
}

fn flux_ks(name: &str) -> crate::kube::ownership::Manager {
    crate::kube::ownership::Manager::Flux {
        kind: crate::models::FluxResourceKind::Kustomization,
        namespace: "flux-system".into(),
        name: name.into(),
    }
}

#[test]
fn e_on_a_patchable_native_kind_checks_ownership_before_editing() {
    let mut app = create_test_app(false);
    open_editable_list(&mut app, "", "ConfigMap", "configmaps");
    assert!(footer_keys(&app).contains(&("e", "Edit")));

    app.handle_key(make_key(KeyCode::Char('e')));
    assert_eq!(app.view_state.current_view, View::ResourceEdit);
    let target = app.async_state.edit_preflight.pending().cloned().unwrap();
    assert_eq!(target, ObjectRef::native("v1", "ConfigMap", "apps", "web"));
    assert_eq!(app.async_state.edit_pending.as_ref(), Some(&target));

    // Unmanaged: straight to the editor.
    let _ = app.async_state.edit_preflight.dispatch();
    app.on_edit_preflight(preflight(crate::kube::ownership::ManagerLookup::Unmanaged));
    assert!(app.async_state.confirmation_pending.is_none());
    assert!(app.async_state.edit_full_yaml.is_some());
}

#[test]
fn editing_a_flux_managed_object_warns_and_respects_the_answer() {
    use crate::kube::ownership::ManagerLookup;
    let mut app = create_test_app(false);
    add_resource(&mut app); // Kustomization flux-system/my-kustomization, not suspended
    open_editable_list(&mut app, "", "ConfigMap", "configmaps");
    app.handle_key(make_key(KeyCode::Char('e')));
    let _ = app.async_state.edit_preflight.dispatch();
    app.on_edit_preflight(preflight(ManagerLookup::Managed(flux_ks(
        "my-kustomization",
    ))));

    let message = app.confirmation_message().unwrap();
    assert!(
        message.contains("managed by Flux Kustomization flux-system/my-kustomization"),
        "{message}"
    );
    assert!(message.contains("next reconcile will revert"), "{message}");
    assert!(
        app.async_state.edit_full_yaml.is_none(),
        "editor waits for y"
    );

    // n backs out of the edit entirely.
    app.handle_key(make_key(KeyCode::Char('n')));
    assert_eq!(app.view_state.current_view, View::KindList);
    assert!(app.async_state.edit_pending.is_none());

    // y opens the editor.
    app.handle_key(make_key(KeyCode::Char('e')));
    let _ = app.async_state.edit_preflight.dispatch();
    app.on_edit_preflight(preflight(ManagerLookup::Managed(flux_ks(
        "my-kustomization",
    ))));
    app.handle_key(make_key(KeyCode::Char('y')));
    assert!(app.async_state.edit_full_yaml.is_some());
    assert_eq!(app.view_state.current_view, View::ResourceEdit);
}

#[test]
fn a_suspended_flux_manager_gets_its_own_warning() {
    use crate::kube::ownership::{ManagerLookup, OwnerRef, Resolved};
    let mut app = create_test_app(false);
    add_resource(&mut app);
    let key = "Kustomization:flux-system:my-kustomization";
    let mut suspended = app.state.get(key).unwrap();
    suspended.suspended = Some(true);
    app.state.upsert(key.to_string(), suspended);
    let target = ObjectRef::native("v1", "Pod", "apps", "web-abc");

    // Through an owner chain: the pod's Deployment is Flux-managed.
    let owned = ManagerLookup::Owned {
        owner: OwnerRef {
            api_version: "apps/v1".into(),
            kind: "ReplicaSet".into(),
            name: "web-7b5".into(),
            uid: "rs-1".into(),
        },
        resolved: Some(Resolved::Manager(flux_ks("my-kustomization"))),
        timed_out: false,
    };
    let message = app.edit_warning(&target, &owned, None).unwrap();
    assert!(message.contains("(via ReplicaSet/web-7b5)"), "{message}");
    assert!(message.contains("which is suspended"), "{message}");
    assert!(
        message.contains("stays until Kustomization my-kustomization is resumed"),
        "{message}"
    );

    // A Flux manager outside the watched namespaces: can't know.
    let unknown = app
        .edit_warning(&target, &ManagerLookup::Managed(flux_ks("elsewhere")), None)
        .unwrap();
    assert!(unknown.contains("unless it's suspended"), "{unknown}");

    // Other managers.
    let helm = app
        .edit_warning(
            &target,
            &ManagerLookup::Managed(crate::kube::ownership::Manager::Helm {
                namespace: "apps".into(),
                release: "web".into(),
            }),
            None,
        )
        .unwrap();
    assert!(helm.contains("helm upgrade"), "{helm}");
    let top_owner = app
        .edit_warning(
            &target,
            &ManagerLookup::Owned {
                owner: OwnerRef {
                    api_version: "apps/v1".into(),
                    kind: "ReplicaSet".into(),
                    name: "web-7b5".into(),
                    uid: "rs-1".into(),
                },
                resolved: Some(Resolved::Owner {
                    kind: "Deployment".into(),
                    name: "web".into(),
                }),
                timed_out: false,
            },
            None,
        )
        .unwrap();
    assert!(top_owner.contains("owned by Deployment/web"), "{top_owner}");
    assert_eq!(
        app.edit_warning(&target, &ManagerLookup::Unmanaged, None),
        None
    );
}

#[test]
fn secrets_and_read_only_never_reach_the_editor() {
    let mut app = create_test_app(false);
    open_editable_list(&mut app, "", "Secret", "secrets");
    assert!(!footer_keys(&app).contains(&("e", "Edit")), "no Edit hint");
    app.handle_key(make_key(KeyCode::Char('e')));
    assert_eq!(app.view_state.current_view, View::KindList);
    let (message, _) = app.ui_state.status_message.clone().unwrap();
    assert!(message.contains("Secrets can't be edited"), "{message}");

    let mut app = create_test_app(true);
    open_editable_list(&mut app, "", "ConfigMap", "configmaps");
    app.handle_key(make_key(KeyCode::Char('e')));
    assert_eq!(app.view_state.current_view, View::KindList);
    assert!(app.async_state.edit_preflight.pending().is_none());
}

#[test]
fn a_late_preflight_after_leaving_the_edit_is_ignored() {
    let mut app = create_test_app(false);
    open_editable_list(&mut app, "", "ConfigMap", "configmaps");
    app.handle_key(make_key(KeyCode::Char('e')));
    app.handle_key(make_key(KeyCode::Esc)); // leave before it lands
    app.on_edit_preflight(preflight(crate::kube::ownership::ManagerLookup::Managed(
        flux_ks("x"),
    )));
    assert!(app.async_state.confirmation_pending.is_none());
    assert_eq!(app.view_state.current_view, View::KindList);
}

#[test]
fn patch_actions_fill_in_now() {
    use super::actions::{ActionSpec, Write};
    let spec = ActionSpec::Patch {
        patch: r#"{"metadata":{"annotations":{"example.com/reconcile-at":"{{now}}"}}}"#,
        write: Write {
            verb: "Reconcile",
            done: "Requested reconcile of",
            detail: "",
            kinds: &[],
        },
    };
    let patch = spec
        .patch_document("2026-10-12T00:00:00Z")
        .unwrap()
        .unwrap();
    assert_eq!(
        patch,
        serde_json::json!({"metadata": {"annotations": {"example.com/reconcile-at": "2026-10-12T00:00:00Z"}}})
    );
    let bad = ActionSpec::Patch {
        patch: "{not json",
        write: Write {
            verb: "X",
            done: "X",
            detail: "",
            kinds: &[],
        },
    };
    assert!(bad.patch_document("now").unwrap().is_err());
}

#[test]
fn restart_on_a_cronjob_explains_it_does_not_apply() {
    use crate::kube::workloads::WorkloadRef;
    let mut app = create_test_app(false);
    app.view_state.workload_rows = vec![WorkloadRef {
        kind: "CronJob".into(),
        name: "nightly".into(),
        namespace: "apps".into(),
        indicator: "●".into(),
        status: String::new(),
        api_version: "batch/v1".into(),
    }];
    app.view_state.current_view = View::WorkloadList;
    app.handle_key(make_key(KeyCode::Char('r')));
    assert!(app.async_state.confirmation_pending.is_none());
    let (message, is_error) = app.ui_state.status_message.clone().unwrap();
    assert!(
        is_error && message.contains("CronJob does not support restart"),
        "{message}"
    );
}

#[test]
fn a_suspended_manager_outside_the_watched_namespaces_is_still_recognised() {
    use crate::kube::ownership::ManagerLookup;
    // flux9s scoped to the app's namespace: the Kustomization isn't watched,
    // but the pre-check read it from the cluster.
    let app = create_test_app(false);
    let target = ObjectRef::native("apps/v1", "Deployment", "cabot-cup", "cabot-cup");
    let lookup = ManagerLookup::Managed(flux_ks("apps"));
    let suspended = app.edit_warning(&target, &lookup, Some(true)).unwrap();
    assert!(suspended.contains("which is suspended"), "{suspended}");
    let active = app.edit_warning(&target, &lookup, Some(false)).unwrap();
    assert!(
        active.contains(" — its next reconcile will revert"),
        "{active}"
    );
    let unknown = app.edit_warning(&target, &lookup, None).unwrap();
    assert!(unknown.contains("unless it's suspended"), "{unknown}");
}

#[test]
fn the_watched_state_wins_over_the_fetched_suspend_flag() {
    use crate::kube::ownership::ManagerLookup;
    let mut app = create_test_app(false);
    add_resource(&mut app); // watched, not suspended
    let target = ObjectRef::native("v1", "ConfigMap", "apps", "web");
    let message = app
        .edit_warning(
            &target,
            &ManagerLookup::Managed(flux_ks("my-kustomization")),
            Some(true),
        )
        .unwrap();
    assert!(!message.contains("suspended"), "{message}");
}

// --- #266: trace, graph, and jump to what manages a native object -------

/// A Deployment list whose rows are managed as given.
fn deploy_list(app: &mut App, rows: &[(&str, crate::kube::ownership::Ownership)]) {
    open_list(app, "apps", "Deployment", "deployments", &[]);
    let snapshot = crate::kube::kind_list::KindListSnapshot {
        columns: vec![],
        rows: rows
            .iter()
            .map(|(name, ownership)| crate::kube::kind_list::KindRow {
                labels: Default::default(),
                annotations: Default::default(),
                namespace: "apps".into(),
                name: name.to_string(),
                health: crate::kube::object_status::ObjectHealth::Current,
                message: String::new(),
                cells: vec![],
                created: None,
                ownership: ownership.clone(),
                resolved: None,
                flux_probe: None,
                orphan: None,
            })
            .collect(),
        total: rows.len(),
    };
    app.async_state.kind_list.set_result(snapshot);
    app.view_state.selected_index = 0;
}

fn has_hint(app: &App, key: &str) -> bool {
    footer_keys(app).iter().any(|(k, _)| *k == key)
}

#[test]
fn native_trace_graph_and_manager_keys_show_only_for_flux_managed_objects() {
    use crate::kube::ownership::{Manager, OwnerRef, Ownership, Resolved};
    let mut app = create_test_app(false);
    let owned = OwnerRef {
        api_version: "apps/v1".into(),
        kind: "ReplicaSet".into(),
        name: "web-7b5".into(),
        uid: "rs-1".into(),
    };
    deploy_list(
        &mut app,
        &[
            ("flux", Ownership::Managed(flux_ks("apps"))),
            (
                "helm",
                Ownership::Managed(Manager::Helm {
                    namespace: "apps".into(),
                    release: "helm".into(),
                }),
            ),
            ("bare", Ownership::Unmanaged),
            ("owned", Ownership::Owned(owned)),
        ],
    );

    // Flux-managed: t / g / m offered and wired to that manager.
    assert!(has_hint(&app, "t") && has_hint(&app, "g") && has_hint(&app, "m"));
    assert_eq!(
        app.target_flux_manager(),
        Some(ResourceKey::new("Kustomization", "flux-system", "apps"))
    );

    // Helm, unmanaged, and a chain still resolving: nothing to act on.
    for index in 1..=3 {
        app.view_state.selected_index = index;
        assert_eq!(app.target_flux_manager(), None, "row {index}");
        assert!(!has_hint(&app, "t") && !has_hint(&app, "g") && !has_hint(&app, "m"));
        assert!(app.action_for(&make_key(KeyCode::Char('g'))).is_none());
    }

    // Once the owner chain resolves to Flux, the keys appear.
    let mut snapshot = app.async_state.kind_list.result().cloned().unwrap();
    snapshot.rows[3].resolved = Some(Resolved::Manager(flux_ks("apps")));
    app.async_state.kind_list.set_result(snapshot);
    assert!(has_hint(&app, "g"));
}

#[test]
fn g_on_a_native_object_opens_its_managers_graph_marking_it() {
    use crate::kube::ownership::Ownership;
    let mut app = create_test_app(false);
    deploy_list(&mut app, &[("web", Ownership::Managed(flux_ks("apps")))]);

    app.handle_key(make_key(KeyCode::Char('g')));
    assert_eq!(app.view_state.current_view, View::ResourceGraph);
    let request = app.async_state.graph.pending().cloned().unwrap();
    assert_eq!(
        request.root,
        ResourceKey::new("Kustomization", "flux-system", "apps")
    );
    assert_eq!(
        request.highlight,
        Some(ObjectRef::native("apps/v1", "Deployment", "apps", "web"))
    );
    assert!(
        app.selection_state.native_object.is_none(),
        "the graph is the manager's: Flux keys apply"
    );

    // The graph lands focused on the workload group listing the Deployment.
    use crate::trace::{NodeType, ResourceGraph};
    let mut graph = ResourceGraph::new();
    graph.add_node(graph_node("Kustomization", "apps", NodeType::Object));
    let mut group = graph_node("Workloads", "Workloads (1)", NodeType::WorkloadGroup);
    group.id = "workloadgroup:apps".into();
    group.description = Some(
        crate::kube::workloads::WorkloadRef {
            kind: "Deployment".into(),
            name: "web".into(),
            namespace: "apps".into(),
            indicator: "●".into(),
            status: "Replicas: 1/1".into(),
            api_version: "apps/v1".into(),
        }
        .to_graph_line(),
    );
    graph.add_node(group);
    let web = ResourceKey::new("Deployment", "apps", "web");
    app.set_graph_result(super::state::GraphResult {
        graph,
        highlight: Some(web.clone()),
    });
    assert_eq!(app.view_state.graph_focus_index, Some(1));
    assert_eq!(app.view_state.graph_highlight, Some(web));

    // Back returns to the list it came from.
    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(app.view_state.current_view, View::KindList);
}

#[test]
fn a_kind_list_filter_is_not_a_flux_filter_in_views_opened_from_it() {
    use crate::kube::ownership::Ownership;
    let mut app = create_test_app(false);
    add_resource(&mut app);
    deploy_list(&mut app, &[("web", Ownership::Managed(flux_ks("apps")))]);
    app.view_state.filter = "web".into();
    app.handle_key(make_key(KeyCode::Char('g')));
    assert_eq!(app.view_state.current_view, View::ResourceGraph);
    assert_eq!(app.flux_filter(), "", "the filter belongs to the kind list");
    assert_eq!(app.get_filtered_resources().len(), 1);

    // Back on the list, the filter is still applied there.
    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(app.view_state.current_view, View::KindList);
    assert_eq!(app.view_state.filter, "web");
}

#[test]
fn m_opens_the_manager_detail_when_watched_else_its_describe() {
    use crate::kube::ownership::Ownership;
    let mut app = create_test_app(false);
    add_resource(&mut app); // Kustomization flux-system/my-kustomization
    deploy_list(
        &mut app,
        &[
            ("web", Ownership::Managed(flux_ks("my-kustomization"))),
            ("api", Ownership::Managed(flux_ks("elsewhere"))),
        ],
    );

    app.handle_key(make_key(KeyCode::Char('m')));
    assert_eq!(app.view_state.current_view, View::ResourceDetail);
    assert_eq!(
        app.selection_state.selected_resource_key.as_deref(),
        Some("Kustomization:flux-system:my-kustomization")
    );
    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(app.view_state.current_view, View::KindList);

    // Not watched (another namespace): fetched into describe.
    app.view_state.selected_index = 1;
    app.handle_key(make_key(KeyCode::Char('m')));
    assert_eq!(app.view_state.current_view, View::ResourceDescribe);
    assert_eq!(
        app.async_state.describe.pending().cloned(),
        Some(ResourceKey::new("Kustomization", "flux-system", "elsewhere").into())
    );
    assert!(app.selection_state.native_object.is_none());
}

#[test]
fn t_on_a_native_object_traces_it_by_api_version() {
    use crate::kube::ownership::Ownership;
    let mut app = create_test_app(false);
    deploy_list(&mut app, &[("web", Ownership::Managed(flux_ks("apps")))]);
    app.handle_key(make_key(KeyCode::Char('t')));
    let target = ObjectRef::native("apps/v1", "Deployment", "apps", "web");
    assert_eq!(
        app.async_state.trace.pending().cloned(),
        Some(TraceRequest::Object(target.clone()))
    );
    assert_eq!(
        app.selection_state.native_object, None,
        "nothing changes until the trace answers"
    );

    // The result opens the trace; from there g / m follow its manager.
    app.set_trace_response(Ok(traced(target.clone())));
    assert_eq!(app.selection_state.native_object, Some(target.clone()));
    assert_eq!(app.view_state.current_view, View::ResourceTrace);
    assert!(!has_hint(&app, "t"), "already on its trace");
    assert!(has_hint(&app, "g") && has_hint(&app, "m"));
    assert_eq!(
        app.target_flux_manager(),
        Some(ResourceKey::new("Kustomization", "flux-system", "apps"))
    );
    // y / d from the trace open the same native object.
    app.handle_key(make_key(KeyCode::Char('y')));
    assert_eq!(app.view_state.current_view, View::ResourceYAML);
    assert_eq!(app.async_state.yaml.pending().cloned(), Some(target));
}

fn trace_node(kind: &str, namespace: &str, name: &str) -> crate::trace::TraceNode {
    crate::trace::TraceNode {
        kind: kind.into(),
        api_version: None,
        name: name.into(),
        namespace: namespace.into(),
        status: None,
        spec: None,
    }
}

/// Deployment apps/web, managed by Kustomization flux-system/apps.
fn native_trace() -> crate::trace::TraceResult {
    crate::trace::TraceResult {
        object: trace_node("Deployment", "apps", "web"),
        chain: vec![
            trace_node("Deployment", "apps", "web"),
            trace_node("Kustomization", "flux-system", "apps"),
        ],
        source: Some(crate::trace::TraceSource::of(
            &trace_node("Kustomization", "flux-system", "apps"),
            trace_node("GitRepository", "flux-system", "flux-system"),
        )),
        outcome: crate::trace::TraceOutcome::Flux,
    }
}

#[test]
fn trace_command_takes_a_namespace() {
    let mut app = create_test_app(false);
    app.namespace = Some("apps".into());
    assert_eq!(
        trace_command(&mut app, "trace ks/podinfo -n flux-system"),
        traces("Kustomization", "flux-system", "podinfo")
    );
    assert_eq!(
        trace_command(&mut app, "trace --namespace=team ks/podinfo"),
        traces("Kustomization", "team", "podinfo")
    );
    assert_eq!(trace_command(&mut app, "trace ks/podinfo -n"), None);
    let (message, is_error) = app.ui_state.status_message.clone().unwrap();
    assert!(is_error && message.contains("-n"), "{message}");
}

#[test]
fn trace_command_searches_all_namespaces_without_n() {
    let mut app = create_test_app(false);
    app.namespace = None;

    // Anything that isn't a Flux kind asks the cluster (by name here; a
    // discovered alias would carry its apiVersion).
    assert_eq!(
        trace_command(&mut app, "trace Deployment/flux-operator"),
        Some(TraceRequest::Search {
            kind: "Deployment".into(),
            api_version: None,
            name: "flux-operator".into(),
        })
    );

    // Flux kinds are answered from the watched state.
    add_resource(&mut app); // Kustomization flux-system/my-kustomization
    assert_eq!(
        trace_command(&mut app, "trace ks/my-kustomization"),
        traces("Kustomization", "flux-system", "my-kustomization")
    );
    assert_eq!(trace_command(&mut app, "trace ks/missing"), None);
    let (message, _) = app.ui_state.status_message.clone().unwrap();
    assert!(
        message.contains("No Kustomization named missing"),
        "{message}"
    );

    // Several matches: listed, with the way to pick one.
    let mut other = app
        .state
        .get("Kustomization:flux-system:my-kustomization")
        .unwrap();
    other.namespace = "team".into();
    app.state.upsert(
        crate::watcher::ResourceKey::new("Kustomization", "team", "my-kustomization")
            .to_key_string(),
        other,
    );
    assert_eq!(trace_command(&mut app, "trace ks/my-kustomization"), None);
    let (message, is_error) = app.ui_state.status_message.clone().unwrap();
    assert!(
        is_error && message.contains("flux-system, team") && message.contains("-n <namespace>"),
        "{message}"
    );
}

fn traced(target: ObjectRef) -> super::state::TraceResponse {
    super::state::TraceResponse::Traced {
        target,
        trace: Box::new(native_trace()),
    }
}

#[test]
fn a_search_commits_the_object_it_found_as_the_subject() {
    let mut app = create_test_app(false);
    let found = ObjectRef::native("apps/v1", "Deployment", "apps", "web");
    app.set_trace_response(Ok(traced(found.clone())));
    assert_eq!(app.selection_state.native_object, Some(found));
    assert_eq!(
        app.selection_state.selected_resource_key.as_deref(),
        Some("Deployment:apps:web")
    );
}

/// A failed or ambiguous trace leaves the current view exactly as it was —
/// the Flux YAML keeps its subject and its Flux keys.
#[test]
fn a_failed_trace_changes_nothing_on_screen() {
    let mut app = create_test_app(false);
    add_resource(&mut app);
    app.view_state.current_view = View::ResourceList;
    app.handle_key(make_key(KeyCode::Char('y')));
    assert_eq!(app.view_state.current_view, View::ResourceYAML);
    let subject = app.selection_state.selected_resource_key.clone();
    let footer = footer_keys(&app);

    // :trace of a native object that turns out not to exist…
    trace_command(&mut app, "trace Deployment/typo -n apps");
    assert_eq!(app.selection_state.native_object, None);
    app.set_trace_response(Err(anyhow::anyhow!("deployments \"typo\" not found")));
    assert_eq!(app.view_state.current_view, View::ResourceYAML);
    assert_eq!(app.selection_state.selected_resource_key, subject);
    assert_eq!(app.selection_state.native_object, None);
    assert_eq!(
        footer_keys(&app),
        footer,
        "the Flux footer, not the native one"
    );
    assert!(app.action_for(&make_key(KeyCode::Char('R'))).is_some());

    // …or a search with several matches, from a Flux detail view.
    app.view_state.current_view = View::ResourceDetail;
    app.namespace = None;
    trace_command(&mut app, "trace Deployment/web");
    app.set_trace_response(Ok(super::state::TraceResponse::Ambiguous {
        target: "Deployment/web".into(),
        namespaces: vec!["a".into(), "b".into()],
    }));
    assert_eq!(app.selection_state.selected_resource_key, subject);
    let (message, is_error) = app.ui_state.status_message.clone().unwrap();
    assert!(
        is_error && message.contains("2 namespaces (a, b)"),
        "{message}"
    );
}

/// `t` on a kind-list row whose trace fails leaves nothing behind: back on
/// the Flux list, `t` traces a Kustomization with the Flux keys.
#[test]
fn a_failed_native_trace_does_not_leak_into_flux_traces() {
    use crate::kube::ownership::Ownership;
    let mut app = create_test_app(false);
    add_resource(&mut app);
    deploy_list(&mut app, &[("web", Ownership::Managed(flux_ks("apps")))]);
    app.handle_key(make_key(KeyCode::Char('t')));
    app.set_trace_response(Err(anyhow::anyhow!("forbidden")));
    assert_eq!(app.selection_state.native_object, None);

    // The first Esc dismisses the error, the second goes back.
    app.handle_key(make_key(KeyCode::Esc));
    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(app.view_state.current_view, View::ResourceList);
    app.handle_key(make_key(KeyCode::Char('t')));
    let target = match app.async_state.trace.pending().cloned() {
        Some(TraceRequest::Object(target)) => target,
        other => panic!("expected an object trace, got {other:?}"),
    };
    assert_eq!(target.api_version, None, "a Flux resource");
    app.set_trace_response(Ok(traced(target)));
    assert_eq!(app.view_state.current_view, View::ResourceTrace);
    assert_eq!(app.selection_state.native_object, None);
    assert!(has_hint(&app, "R"), "Flux operations still apply");
}

#[test]
fn workload_detail_offers_its_flux_manager() {
    let mut app = create_test_app(false);
    let mut data = workload_data(&["web-1"]);
    app.view_state.current_view = View::WorkloadDetail;
    app.async_state.workload.set_result(data.clone());
    assert!(!has_hint(&app, "m"), "Managed By not known yet");

    data.managed_by = Some(crate::kube::ownership::ManagedBy {
        text: "Flux Kustomization flux-system/apps".into(),
        flux: Some(ResourceKey::new("Kustomization", "flux-system", "apps")),
    });
    app.async_state.workload.set_result(data.clone());
    assert!(has_hint(&app, "t") && has_hint(&app, "g") && has_hint(&app, "m"));
    assert_eq!(
        app.native_subject(),
        Some(ObjectRef::native(
            "apps/v1",
            &data.kind,
            &data.namespace,
            &data.name
        ))
    );
}

#[test]
fn native_yaml_resolves_its_manager_in_the_background() {
    use super::state::ManagerResolution;
    let mut app = create_test_app(false);
    app.view_state.current_view = View::ResourceYAML;
    app.selection_state.native_object = Some(ObjectRef::native("v1", "Pod", "apps", "web-1"));

    // Labelled: known at once.
    app.set_yaml_result(
        serde_json::json!({"metadata": {"name": "cm", "uid": "u0", "labels": {
        "kustomize.toolkit.fluxcd.io/name": "apps",
        "kustomize.toolkit.fluxcd.io/namespace": "flux-system"}}}),
    );
    assert!(app.async_state.describe_manager.pending().is_none());
    assert!(has_hint(&app, "m"));

    // Owned: resolved in the background, then offered.
    app.set_yaml_result(
        serde_json::json!({"metadata": {"name": "web-1", "uid": "u1",
        "namespace": "apps", "ownerReferences": [{"apiVersion": "apps/v1",
        "kind": "ReplicaSet", "name": "web-7b5", "uid": "rs", "controller": true}]}}),
    );
    assert!(app.async_state.describe_manager.pending().is_some());
    assert!(!has_hint(&app, "m"));
    let resolved = |uid: &str| ManagerResolution {
        uid: uid.into(),
        managed_by: crate::kube::ownership::ManagedBy {
            text: "Flux Kustomization flux-system/apps (via ReplicaSet/web-7b5)".into(),
            flux: Some(ResourceKey::new("Kustomization", "flux-system", "apps")),
        },
    };
    app.set_manager_resolution(resolved("someone-else"));
    assert!(!has_hint(&app, "m"), "a late answer for another object");
    app.set_manager_resolution(resolved("u1"));
    assert!(has_hint(&app, "m"));
}

// --- #302: kind sets, user views, and -c --------------------------------

fn with_views(app: &mut App, views: &[(&str, &[&str])]) {
    app.config.views = views
        .iter()
        .map(|(name, kinds)| {
            (
                name.to_string(),
                crate::config::ViewConfig {
                    kinds: kinds.iter().map(|k| k.to_string()).collect(),
                    ..Default::default()
                },
            )
        })
        .collect();
}

fn add_flux(app: &mut App, kind: &str, name: &str) {
    let mut resource = app
        .state
        .get("Kustomization:flux-system:my-kustomization")
        .unwrap_or_else(|| panic!("add_resource first"));
    resource.resource_type = kind.to_string();
    resource.name = name.to_string();
    app.state.upsert(
        crate::watcher::ResourceKey::new(kind, "flux-system", name).to_key_string(),
        resource,
    );
}

fn run(app: &mut App, cmd: &str) {
    app.ui_state.command_buffer = cmd.to_string();
    app.execute_command();
}

fn listed_kinds(app: &App) -> Vec<String> {
    let mut kinds: Vec<String> = app
        .get_filtered_resources()
        .into_iter()
        .map(|r| r.resource_type)
        .collect();
    kinds.sort();
    kinds.dedup();
    kinds
}

#[test]
fn a_kind_set_shows_several_flux_kinds_at_once() {
    let mut app = create_test_app(false);
    add_resource(&mut app);
    add_flux(&mut app, "HelmRelease", "podinfo");
    add_flux(&mut app, "GitRepository", "flux-system");

    run(&mut app, "ks,hr");
    assert_eq!(
        app.view_state.kind_filter.kinds(),
        ["Kustomization", "HelmRelease"]
    );
    assert_eq!(listed_kinds(&app), ["HelmRelease", "Kustomization"]);

    // Spaces are fine; unknown kinds are refused, and the list keeps what
    // it showed.
    run(&mut app, "hr, gitrepo");
    assert_eq!(listed_kinds(&app), ["GitRepository", "HelmRelease"]);
    run(&mut app, "ks,bogus");
    let (message, is_error) = app.ui_state.status_message.clone().unwrap();
    assert!(
        is_error && message.contains("Unknown kind 'bogus'"),
        "{message}"
    );
    assert_eq!(listed_kinds(&app), ["GitRepository", "HelmRelease"]);

    run(&mut app, "all");
    assert!(app.view_state.kind_filter.is_all());
}

#[test]
fn a_view_opens_its_kinds_and_wins_over_a_kind_name() {
    let mut app = create_test_app(false);
    add_resource(&mut app);
    add_flux(&mut app, "HelmRelease", "podinfo");
    with_views(&mut app, &[("Apps", &["ks", "hr"]), ("ks", &["hr"])]);

    run(&mut app, "apps"); // case-insensitive
    assert_eq!(app.view_state.kind_filter.view(), Some("Apps"));
    assert_eq!(listed_kinds(&app), ["HelmRelease", "Kustomization"]);

    // A view named like a kind alias stands in for it…
    run(&mut app, "ks");
    assert_eq!(app.view_state.kind_filter.single(), Some("HelmRelease"));
    // …the kind's other names still work.
    run(&mut app, "kustomization");
    assert_eq!(app.view_state.kind_filter.single(), Some("Kustomization"));
}

#[test]
fn flux9s_commands_win_over_views_and_broken_views_say_why() {
    let mut app = create_test_app(false);
    with_views(
        &mut app,
        &[("pulse", &["ks"]), ("mixed", &["ks", "deploy"])],
    );
    app.view_state.current_view = View::ResourceList;

    run(&mut app, "pulse");
    assert_eq!(app.view_state.current_view, View::Pulse, "the command wins");

    app.view_state.current_view = View::ResourceList;
    run(&mut app, "mixed");
    assert_eq!(app.view_state.kind_filter.view(), Some("mixed"));
    assert_eq!(
        app.view_state.kind_filter.native_kinds()[0].token,
        "deploy",
        "Kubernetes kinds mix in"
    );
}

#[test]
fn startup_command_runs_like_a_typed_one() {
    let mut app = create_test_app(false);
    with_views(&mut app, &[("apps", &["ks", "hr"])]);
    app.run_startup_command(":apps");
    assert_eq!(app.view_state.kind_filter.view(), Some("apps"));
    assert!(app.ui_state.command_buffer.is_empty() && !app.ui_state.command_mode);

    app.run_startup_command("ks,hr");
    assert_eq!(app.view_state.kind_filter.kinds().len(), 2);
    app.run_startup_command("pulse");
    assert_eq!(app.view_state.current_view, View::Pulse);
}

#[test]
fn default_filter_takes_kinds_or_a_view() {
    let mut app = create_test_app(false);
    with_views(&mut app, &[("apps", &["ks", "hr"])]);
    // As `config set` stores it, and as older configs have it.
    app.apply_default_filter("Kustomization,HelmRelease")
        .unwrap();
    assert_eq!(app.view_state.kind_filter.kinds().len(), 2);
    app.apply_default_filter("Kustomization").unwrap();
    assert_eq!(app.view_state.kind_filter.single(), Some("Kustomization"));
    app.apply_default_filter("apps").unwrap();
    assert_eq!(app.view_state.kind_filter.view(), Some("apps"));
    // A Flux-adjacent kind isn't known at connect yet: kept, as before #302.
    app.apply_default_filter("RuntimeOnlyKind").unwrap();
    assert_eq!(app.view_state.kind_filter.single(), Some("RuntimeOnlyKind"));
    app.apply_default_filter("apps").unwrap();
    // Kubernetes kinds mix in (#304).
    app.apply_default_filter("ks,deploy").unwrap();
    assert_eq!(app.view_state.kind_filter.native_kinds()[0].token, "deploy");
}

#[test]
fn tab_completes_views_and_the_last_kind_of_a_set() {
    let mut app = create_test_app(false);
    with_views(&mut app, &[("apps", &["ks", "hr"])]);
    app.ui_state.command_buffer = "ap".into();
    app.autocomplete_command();
    assert_eq!(app.ui_state.command_buffer, "apps");

    app.ui_state.command_buffer = "ks,helmr".into();
    app.autocomplete_command();
    assert_eq!(app.ui_state.command_buffer, "ks,helmrelease");

    // Nothing after the comma: nothing to complete.
    app.ui_state.command_buffer = "ks,".into();
    app.autocomplete_command();
    assert_eq!(app.ui_state.command_buffer, "ks,");
}

#[test]
fn startup_command_q_quits() {
    let mut app = create_test_app(false);
    assert!(app.run_startup_command("q"));
    assert!(!app.run_startup_command("pulse"));
}

#[test]
fn a_view_hiding_a_discovered_kind_is_warned_about_once() {
    let mut app = create_test_app(false);
    // `zt9` is only known once discovery registers the Flux-adjacent kind.
    with_views(&mut app, &[("zt9", &["ks"])]);
    app.warn_views_shadowing_discovered_kinds();
    assert!(app.ui_state.status_message.is_none(), "not a kind yet");

    crate::models::extra_kinds::global().insert(crate::models::extra_kinds::ExtraKind {
        group: "warn.example.com".into(),
        version: "v1".into(),
        kind: "WarnOnceTest".into(),
        plural: "warnoncetests".into(),
        short_names: vec!["zt9".into()],
    });
    app.warn_views_shadowing_discovered_kinds();
    let (message, _) = app.ui_state.status_message.take().unwrap();
    assert!(
        message.contains("view 'zt9' hides the WarnOnceTest kind"),
        "{message}"
    );

    // Rediscovery (context switch, :native) doesn't repeat it.
    app.warn_views_shadowing_discovered_kinds();
    assert!(app.ui_state.status_message.is_none());
    crate::models::extra_kinds::global().remove("WarnOnceTest");
}

#[test]
fn help_lists_views_and_restricted_kinds_follow_the_set() {
    let mut app = create_test_app(false);
    with_views(&mut app, &[("apps", &["ks", "hr"])]);
    assert_eq!(
        app.view_help(),
        [(":apps".to_string(), "ks, hr".to_string())]
    );

    app.forbidden_watchers.insert("HelmRelease".to_string());
    app.view_state.kind_filter = KindFilter::parse("ks,hr").unwrap();
    assert!(
        app.access_notice()
            .unwrap()
            .contains("can't list HelmRelease")
    );
    app.view_state.kind_filter = KindFilter::parse("ks,gitrepo").unwrap();
    assert_eq!(app.access_notice(), None);
}

// --- #306: view sort and namespace -------------------------------------

fn listed(app: &App) -> Vec<String> {
    app.get_filtered_resources()
        .into_iter()
        .map(|r| format!("{}/{}", r.resource_type, r.name))
        .collect()
}

#[test]
fn a_kind_set_lists_its_kinds_in_the_order_given() {
    let mut app = create_test_app(false);
    add_resource(&mut app); // Kustomization flux-system/my-kustomization
    add_flux(&mut app, "HelmRelease", "podinfo");

    run(&mut app, "ks,hr");
    assert_eq!(
        listed(&app),
        ["Kustomization/my-kustomization", "HelmRelease/podinfo"],
        "Kustomizations first, as typed — not alphabetical"
    );
    run(&mut app, "hr,ks");
    assert_eq!(
        listed(&app),
        ["HelmRelease/podinfo", "Kustomization/my-kustomization"]
    );
    // `T` groups by kind in the set's order too; `TT` reverses it.
    run(&mut app, "ks,hr");
    app.toggle_sort(super::state::SortField::Type);
    assert_eq!(listed(&app)[0], "Kustomization/my-kustomization");
    app.toggle_sort(super::state::SortField::Type);
    assert_eq!(listed(&app)[0], "HelmRelease/podinfo");

    // Without a set, kinds sort alphabetically as before.
    run(&mut app, "all");
    app.view_state.sort_field = super::state::SortField::Default;
    app.view_state.sort_reverse = false;
    assert_eq!(listed(&app)[0], "HelmRelease/podinfo");
}

#[test]
fn a_view_applies_its_sort_and_namespace() {
    let mut app = create_test_app(false);
    app.namespace = Some("flux-system".into());
    with_views(&mut app, &[("apps", &["ks", "hr"])]);
    let view = app.config.views.get_mut("apps").unwrap();
    view.sort = Some("-age".into());
    view.namespace = Some("all".into());

    run(&mut app, "apps");
    assert_eq!(app.view_state.sort_field, super::state::SortField::Age);
    assert!(app.view_state.sort_reverse);
    assert_eq!(app.namespace, None, "all: every namespace, like :ns all");
    assert_eq!(app.view_state.kind_filter.view(), Some("apps"));
    assert_eq!(
        app.view_help(),
        [(
            ":apps".to_string(),
            "ks, hr · ns all · sort -age".to_string()
        )]
    );
}

#[test]
fn a_broken_view_changes_nothing() {
    let mut app = create_test_app(false);
    app.namespace = Some("flux-system".into());
    with_views(&mut app, &[("apps", &["ks"])]);
    let view = app.config.views.get_mut("apps").unwrap();
    view.sort = Some("size".into());
    view.namespace = Some("elsewhere".into());

    run(&mut app, "apps");
    let (message, is_error) = app.ui_state.status_message.clone().unwrap();
    assert!(
        is_error && message.contains("sort: Unknown sort 'size'"),
        "{message}"
    );
    assert_eq!(
        app.namespace.as_deref(),
        Some("flux-system"),
        "not switched"
    );
    assert!(app.view_state.kind_filter.is_all());
}

#[test]
fn n_scopes_a_view_or_kind_set_to_a_namespace() {
    let mut app = create_test_app(false);
    app.namespace = Some("flux-system".into());
    with_views(&mut app, &[("apps", &["ks", "hr"])]);

    run(&mut app, "ks,hr -n apps");
    assert_eq!(app.namespace.as_deref(), Some("apps"));
    assert_eq!(app.view_state.kind_filter.kinds().len(), 2);

    run(&mut app, "apps -n all");
    assert_eq!(app.namespace, None);
    assert_eq!(app.view_state.kind_filter.view(), Some("apps"));

    run(&mut app, "pulse -n apps");
    let (message, is_error) = app.ui_state.status_message.clone().unwrap();
    assert!(
        is_error && message.contains("-n works with views and kinds"),
        "{message}"
    );
    assert_eq!(app.namespace, None, "unchanged");
}

#[test]
fn n_wins_over_a_views_own_namespace() {
    let mut app = create_test_app(false);
    app.namespace = Some("flux-system".into());
    with_views(&mut app, &[("apps", &["ks", "hr"])]);
    app.config.views.get_mut("apps").unwrap().namespace = Some("all".into());

    run(&mut app, "apps -n prod");
    assert_eq!(
        app.namespace.as_deref(),
        Some("prod"),
        "-n, not the view's 'all'"
    );
    run(&mut app, "apps");
    assert_eq!(app.namespace, None, "without -n, the view's own namespace");
}

/// `-n` checks what it opens before switching: a bad kind set or a broken
/// view leaves the namespace (and its watches) alone.
#[test]
fn n_with_a_bad_kind_set_or_view_leaves_the_namespace_alone() {
    let mut app = create_test_app(false);
    app.namespace = Some("flux-system".into());
    with_views(&mut app, &[("broken", &["ks"])]);
    app.config.views.get_mut("broken").unwrap().sort = Some("size".into());

    for cmd in ["ks,bogus -n prod", "broken -n prod"] {
        run(&mut app, cmd);
        assert_eq!(app.namespace.as_deref(), Some("flux-system"), "{cmd}");
        assert!(
            app.ui_state
                .status_message
                .as_ref()
                .is_some_and(|(_, e)| *e),
            "{cmd}"
        );
    }
}

#[test]
fn n_with_a_kubernetes_kind_during_discovery_waits_for_it() {
    let mut app = create_test_app(false);
    app.namespace = Some("flux-system".into());
    app.request_kind_discovery();
    run(&mut app, "deploy -n prod");
    assert_eq!(
        app.pending_kind_command.as_ref().map(|p| p.token.as_str()),
        Some("deploy")
    );
    assert_eq!(app.namespace.as_deref(), Some("prod"));
}

#[test]
fn a_kind_set_puts_its_kinds_first_across_namespaces() {
    let mut app = create_test_app(false);
    add_resource(&mut app); // Kustomization flux-system/my-kustomization
    let mut hr = app
        .state
        .get("Kustomization:flux-system:my-kustomization")
        .unwrap();
    hr.resource_type = "HelmRelease".into();
    hr.name = "podinfo".into();
    hr.namespace = "apps".into(); // sorts before flux-system
    app.state.upsert(
        crate::watcher::ResourceKey::new("HelmRelease", "apps", "podinfo").to_key_string(),
        hr,
    );
    app.namespace = None;

    run(&mut app, "ks,hr");
    assert_eq!(
        listed(&app),
        ["Kustomization/my-kustomization", "HelmRelease/podinfo"],
        "the kinds you listed lead, whatever the namespace"
    );
    run(&mut app, "all");
    assert_eq!(
        listed(&app)[0],
        "HelmRelease/podinfo",
        "all kinds: namespace first"
    );
}

#[test]
fn a_view_can_return_to_the_default_order() {
    let mut app = create_test_app(false);
    app.view_state.sort_field = super::state::SortField::Age;
    with_views(&mut app, &[("apps", &["ks", "hr"])]);
    app.config.views.get_mut("apps").unwrap().sort = Some("default".into());
    run(&mut app, "apps");
    assert_eq!(app.view_state.sort_field, super::state::SortField::Default);
}

#[test]
fn kinds_kept_as_written_match_their_resources_in_any_case() {
    let filter = KindFilter::parse_allowing_unknown("runtimeonlykind")
        .unwrap()
        .0;
    assert!(filter.contains("RuntimeOnlyKind"));
}

#[test]
fn default_sort_applies_and_a_view_sort_wins() {
    let mut app = create_test_app(false);
    app.apply_default_sort("status").unwrap();
    assert_eq!(app.view_state.sort_field, super::state::SortField::Status);
    assert!(
        app.apply_default_sort("size")
            .unwrap_err()
            .contains("defaultSort")
    );

    with_views(&mut app, &[("apps", &["ks", "hr"])]);
    app.config.views.get_mut("apps").unwrap().sort = Some("type".into());
    app.apply_default_filter("apps").unwrap();
    assert_eq!(app.view_state.sort_field, super::state::SortField::Type);
}

// --- Unmanaged / orphaned sweeps (#274) -------------------------------------

fn sweep_request(app: &App) -> crate::kube::sweep::SweepRequest {
    app.async_state
        .sweep
        .pending()
        .cloned()
        .expect("a sweep was requested")
}

#[test]
fn sweeps_need_the_native_preview() {
    let mut app = create_test_app(false);
    app.config.native_resources = false;
    app.view_state.current_view = View::ResourceList;
    run(&mut app, "unmanaged");
    assert_eq!(app.view_state.current_view, View::ResourceList);
    assert!(app.async_state.sweep.pending().is_none());
    assert!(
        app.ui_state
            .status_message
            .as_ref()
            .is_some_and(|(msg, err)| *err && msg.contains(":native"))
    );
}

#[test]
fn unmanaged_sweeps_the_current_namespace_or_the_one_given() {
    use crate::kube::sweep::{SweepScope, SweepShow};
    let mut app = create_test_app(false);
    app.config.native_resources = true;
    app.namespace = Some("apps".into());

    run(&mut app, "unmanaged");
    assert_eq!(app.view_state.current_view, View::OwnershipList);
    let request = sweep_request(&app);
    assert_eq!(request.scope, SweepScope::NotFlux);
    assert_eq!(
        app.view_state.sweep_show,
        SweepShow::All,
        "everything Flux doesn't manage"
    );
    assert_eq!(request.namespace.as_deref(), Some("apps"));

    run(&mut app, "unmanaged all -A");
    let request = sweep_request(&app);
    assert_eq!(request.scope, SweepScope::NotFlux);
    assert_eq!(app.view_state.sweep_show, SweepShow::All);
    assert_eq!(request.namespace, None, "-A sweeps every namespace");

    run(&mut app, "orphaned -n team-a");
    let request = sweep_request(&app);
    assert_eq!(request.scope, SweepScope::NotFlux);
    assert_eq!(app.view_state.sweep_show, SweepShow::Orphaned);
    assert_eq!(request.namespace.as_deref(), Some("team-a"));
}

#[test]
fn orphaned_of_one_flux_object_resolves_kind_and_namespace() {
    use crate::kube::sweep::SweepScope;
    let mut app = create_test_app(false);
    app.config.native_resources = true;
    add_resource(&mut app); // Kustomization flux-system/my-kustomization

    run(&mut app, "orphaned ks/my-kustomization");
    assert_eq!(
        sweep_request(&app).scope,
        SweepScope::OrphansOf(ResourceKey::new(
            "Kustomization",
            "flux-system",
            "my-kustomization"
        )),
        "the one watched object of that name"
    );

    run(&mut app, "orphaned hr/web -n apps");
    assert_eq!(
        sweep_request(&app).scope,
        SweepScope::OrphansOf(ResourceKey::new("HelmRelease", "apps", "web"))
    );

    app.async_state.sweep.clear();
    run(&mut app, "orphaned gitrepo/flux-system");
    assert!(app.async_state.sweep.pending().is_none());
    assert!(
        app.ui_state
            .status_message
            .as_ref()
            .is_some_and(|(msg, err)| *err && msg.contains("can't leave orphans"))
    );
}

#[test]
fn o_drills_into_a_flux_objects_orphans_and_back_returns() {
    use crate::kube::sweep::SweepScope;
    let mut app = create_test_app(false);
    app.config.native_resources = true;
    add_resource(&mut app);
    app.view_state.current_view = View::ResourceList;

    app.view_state.filter = "my-k".to_string();
    app.handle_key(make_key(KeyCode::Char('O')));
    assert_eq!(app.view_state.current_view, View::OwnershipList);
    assert!(
        app.view_state.filter.is_empty(),
        "the sweep starts unfiltered"
    );
    assert!(matches!(
        sweep_request(&app).scope,
        SweepScope::OrphansOf(ref key) if key.name == "my-kustomization"
    ));

    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(app.view_state.current_view, View::ResourceList);
    assert_eq!(app.view_state.filter, "my-k", "the list's filter is back");
}

fn app_with_sweep_rows() -> App {
    use crate::kube::ownership::Manager;
    use crate::kube::standing::{OrphanReason, Standing};
    use crate::kube::sweep::{SweepResult, SweepRow, SweepScope, SweepShow};
    let mut app = create_test_app(false);
    app.config.native_resources = true;
    app.namespace = Some("apps".into());
    run(&mut app, "orphaned");
    let ks = |name: &str| Manager::Flux {
        kind: crate::models::FluxResourceKind::Kustomization,
        namespace: "flux-system".into(),
        name: name.into(),
    };
    let row = |name: &str, standing| SweepRow {
        api_version: "v1".into(),
        kind: "ConfigMap".into(),
        namespace: "apps".into(),
        name: name.into(),
        standing,
        created: None,
    };
    app.async_state.sweep.dispatch();
    app.on_sweep_result(SweepResult {
        rows: vec![
            row(
                "gone",
                Standing::Orphaned(ks("old"), OrphanReason::OwnerGone),
            ),
            row(
                "kept",
                Standing::Orphaned(
                    ks("apps"),
                    OrphanReason::NotInInventory {
                        prune_disabled: true,
                    },
                ),
            ),
        ],
        kinds_scanned: 2,
        ..SweepResult::default()
    });
    assert_eq!(
        app.view_state.sweep_request.as_ref().unwrap().scope,
        SweepScope::NotFlux
    );
    assert_eq!(app.view_state.sweep_show, SweepShow::Orphaned);
    app
}

#[test]
fn sweep_rows_open_as_native_objects_and_jump_to_a_live_owner() {
    let mut app = app_with_sweep_rows();
    // The owner of the first row is gone: nothing to go to.
    assert_eq!(app.target_flux_manager(), None);
    let target = app.native_view_target().unwrap();
    assert_eq!(
        (target.kind.as_str(), target.name.as_str()),
        ("ConfigMap", "gone")
    );

    app.handle_key(make_key(KeyCode::Char('j')));
    assert_eq!(
        app.target_flux_manager(),
        Some(ResourceKey::new("Kustomization", "flux-system", "apps"))
    );

    // Enter describes it; Back returns to the same sweep, not a new one.
    app.handle_key(make_key(KeyCode::Enter));
    assert_eq!(app.view_state.current_view, View::ResourceDescribe);
    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(app.view_state.current_view, View::OwnershipList);
    assert_eq!(
        app.filtered_sweep_rows().len(),
        2,
        "kept while describing a row"
    );
}

#[test]
fn rescan_reruns_the_sweep_and_keeps_the_cursor() {
    let mut app = app_with_sweep_rows();
    app.handle_key(make_key(KeyCode::Char('j')));
    app.handle_key(make_ctrl_key(KeyCode::Char('r')));
    let rows = app.async_state.sweep.pending().cloned();
    assert!(rows.is_some(), "Ctrl-r queues the same sweep");
    app.async_state.sweep.dispatch();
    let again = app_with_sweep_rows()
        .async_state
        .sweep
        .result()
        .unwrap()
        .clone();
    app.on_sweep_result(again);
    assert_eq!(app.selected_sweep_row().unwrap().name, "kept");
}

/// A finished sweep of `namespace` (`None` = every namespace) with one
/// unmanaged ConfigMap in each of `apps` and `web`.
fn app_with_swept(namespace: Option<&str>) -> App {
    use crate::kube::standing::Standing;
    use crate::kube::sweep::{SweepResult, SweepRow};
    let mut app = create_test_app(false);
    app.config.native_resources = true;
    app.namespace = namespace.map(String::from);
    run(&mut app, "unmanaged");
    app.async_state.sweep.dispatch();
    let row = |namespace: &str| SweepRow {
        api_version: "v1".into(),
        kind: "ConfigMap".into(),
        namespace: namespace.into(),
        name: format!("{namespace}-notes"),
        standing: Standing::Unmanaged { created_by: None },
        created: None,
    };
    let rows = ["apps", "web"]
        .into_iter()
        .filter(|ns| namespace.is_none_or(|wanted| wanted == *ns))
        .map(row)
        .collect();
    app.on_sweep_result(SweepResult {
        rows,
        kinds_scanned: 2,
        ..SweepResult::default()
    });
    app
}

fn swept_names(app: &App) -> Vec<String> {
    app.filtered_sweep_rows()
        .iter()
        .map(|row| row.name.clone())
        .collect()
}

#[test]
fn ns_narrows_a_sweep_of_every_namespace_without_rescanning() {
    let mut app = app_with_swept(None);
    assert_eq!(swept_names(&app), ["apps-notes", "web-notes"]);

    run(&mut app, "ns apps");
    assert!(app.async_state.sweep.pending().is_none(), "no rescan");
    assert_eq!(swept_names(&app), ["apps-notes"]);
    assert_eq!(app.view_state.current_view, View::OwnershipList);

    // The sweep still holds every namespace: back to all is a filter too.
    run(&mut app, "ns all");
    assert!(app.async_state.sweep.pending().is_none(), "no rescan");
    assert_eq!(swept_names(&app), ["apps-notes", "web-notes"]);
}

#[test]
fn ns_outside_the_swept_namespace_rescans() {
    let mut app = app_with_swept(Some("apps"));
    assert_eq!(swept_names(&app), ["apps-notes"]);

    run(&mut app, "ns web");
    assert_eq!(
        sweep_request(&app).namespace.as_deref(),
        Some("web"),
        "web wasn't swept"
    );
    assert!(
        app.async_state.sweep.result().is_none(),
        "apps' rows don't stand in for web's"
    );

    let mut app = app_with_swept(Some("apps"));
    run(&mut app, "ns all");
    assert_eq!(sweep_request(&app).namespace, None, "a wider scope rescans");
}

#[test]
fn unmanaged_again_sweeps_the_narrowed_namespace_afresh() {
    let mut app = app_with_swept(None);
    run(&mut app, "ns apps");
    run(&mut app, "unmanaged");
    assert_eq!(sweep_request(&app).namespace.as_deref(), Some("apps"));
    assert!(app.async_state.sweep.result().is_none(), "a fresh scan");
}

#[test]
fn rescan_sweeps_the_shown_namespace_and_keeps_the_rows_meanwhile() {
    let mut app = app_with_swept(None);
    run(&mut app, "ns apps");
    app.handle_key(make_ctrl_key(KeyCode::Char('r')));
    assert_eq!(sweep_request(&app).namespace.as_deref(), Some("apps"));
    assert_eq!(
        swept_names(&app),
        ["apps-notes"],
        "rows stay until the new ones"
    );
}

#[test]
fn an_explicit_scope_shows_what_it_swept() {
    let mut app = create_test_app(false);
    app.config.native_resources = true;
    app.namespace = Some("apps".into());
    run(&mut app, "unmanaged -A");
    assert_eq!(sweep_request(&app).namespace, None);
    assert_eq!(
        app.view_state.sweep_namespace, None,
        "-A shows every namespace, not the session's"
    );
}

#[test]
fn ns_only_filters_one_flux_objects_orphans() {
    use crate::kube::sweep::SweepScope;
    let mut app = create_test_app(false);
    app.config.native_resources = true;
    add_resource(&mut app);
    app.namespace = Some("flux-system".into());
    app.view_state.current_view = View::ResourceList;
    app.handle_key(make_key(KeyCode::Char('O')));
    assert!(matches!(
        sweep_request(&app).scope,
        SweepScope::OrphansOf(_)
    ));
    assert_eq!(
        app.view_state.sweep_namespace, None,
        "an object's orphans show from every namespace"
    );
    app.async_state.sweep.dispatch();
    app.on_sweep_result(crate::kube::sweep::SweepResult::default());

    run(&mut app, "ns apps");
    assert!(app.async_state.sweep.pending().is_none(), "no rescan");
    assert_eq!(app.view_state.sweep_namespace.as_deref(), Some("apps"));
}

#[test]
fn leaving_the_sweep_for_another_list_drops_it() {
    let mut app = app_with_sweep_rows();
    run(&mut app, "flux");
    assert_eq!(app.view_state.current_view, View::ResourceList);
    assert!(app.async_state.sweep.result().is_none());
}

#[test]
fn a_new_sweep_from_a_sweeps_describe_view_keeps_its_request() {
    use crate::kube::sweep::{SweepScope, SweepShow};
    let mut app = app_with_sweep_rows();
    app.handle_key(make_key(KeyCode::Enter));
    assert_eq!(app.view_state.current_view, View::ResourceDescribe);

    run(&mut app, "unmanaged");
    assert_eq!(app.view_state.current_view, View::OwnershipList);
    assert_eq!(
        sweep_request(&app).scope,
        SweepScope::NotFlux,
        "leaving the old sweep must not drop the new one"
    );
    assert_eq!(app.view_state.sweep_show, SweepShow::All);
}

#[test]
fn native_off_closes_sweeps_and_rescans_do_nothing() {
    let mut app = app_with_sweep_rows();
    run(&mut app, "native");
    assert!(!app.config.native_resources);
    assert_eq!(app.view_state.current_view, View::ResourceList);
    assert!(app.view_state.sweep_request.is_none());

    // Even if a rescan were reached, it queues nothing (no discovery while off).
    app.view_state.current_view = View::OwnershipList;
    app.handle_key(make_ctrl_key(KeyCode::Char('r')));
    assert!(app.async_state.sweep.pending().is_none());
}

#[test]
fn a_context_switch_drops_the_sweep_and_late_results_leave_the_cursor_alone() {
    let mut app = app_with_sweep_rows();
    run(&mut app, "flux");
    app.view_state.selected_index = 3;
    // An old sweep's result arriving off its list doesn't move the cursor.
    app.on_sweep_result(crate::kube::sweep::SweepResult::default());
    assert_eq!(app.view_state.selected_index, 3);

    app.view_state.sweep_return = Some(("x".into(), 1, 0));
    app.complete_context_switch("other-cluster".to_string(), None);
    assert!(app.async_state.sweep.result().is_none());
    assert!(app.view_state.sweep_return.is_none());
    assert!(app.view_state.sweep_request.is_none());
}

#[test]
fn flux_kind_commands_and_all_leave_the_sweep_for_the_flux_list() {
    for command in ["ks", "ks,hr", "all"] {
        let mut app = app_with_sweep_rows();
        run(&mut app, command);
        assert_eq!(
            app.view_state.current_view,
            View::ResourceList,
            ":{command}"
        );
        assert!(
            app.async_state.sweep.result().is_none(),
            ":{command} releases the sweep"
        );
    }
}

/// `:ks` / `:all` show the Flux list from every view — not only the ones
/// someone remembered to list (the `:ks`-from-`:unmanaged` bug).
#[test]
fn kind_filters_show_the_flux_list_from_every_view() {
    for &view in View::ALL {
        let mut app = create_test_app(false);
        app.view_state.current_view = view;
        run(&mut app, "ks");
        assert_eq!(
            app.view_state.current_view,
            View::ResourceList,
            ":ks from {view:?}"
        );
        assert_eq!(
            app.view_state.kind_filter.single(),
            Some("Kustomization"),
            "{view:?}"
        );

        app.view_state.current_view = view;
        run(&mut app, "all");
        assert_eq!(
            app.view_state.current_view,
            View::ResourceList,
            ":all from {view:?}"
        );
        assert!(app.view_state.kind_filter.is_all(), "{view:?}");
    }
}

/// A kind typed during discovery opens when it lands only if the user is
/// still on the view they typed it in — from any view, not just lists.
#[test]
fn a_held_kind_opens_only_where_it_was_typed() {
    for &view in View::ALL {
        let mut app = create_test_app(false);
        app.view_state.current_view = view;
        app.hold_kind_command("zzznotakind");
        assert_eq!(
            app.pending_kind_command.as_ref().map(|p| p.view),
            Some(view)
        );
    }

    let mut app = create_test_app(false);
    app.view_state.current_view = View::EventList;
    app.hold_kind_command("zzznotakind");
    app.view_state.current_view = View::Pulse;
    app.on_kind_discovery_complete();
    assert!(app.pending_kind_command.is_none());
    assert_eq!(app.view_state.current_view, View::Pulse, "not yanked away");
}

/// `o` / `u` / `a` switch what a `:unmanaged` sweep shows in place — no
/// rescan — and keep the cursor on the same object when it's still shown.
#[test]
fn sweep_keys_switch_standings_without_rescanning() {
    use crate::kube::ownership::Manager;
    use crate::kube::standing::{OrphanReason, Standing};
    use crate::kube::sweep::{SweepResult, SweepRow, SweepShow};
    let mut app = create_test_app(false);
    app.config.native_resources = true;
    app.namespace = Some("apps".into());
    run(&mut app, "unmanaged");
    let row = |name: &str, standing| SweepRow {
        api_version: "v1".into(),
        kind: "ConfigMap".into(),
        namespace: "apps".into(),
        name: name.into(),
        standing,
        created: None,
    };
    let ks = Manager::Flux {
        kind: crate::models::FluxResourceKind::Kustomization,
        namespace: "flux-system".into(),
        name: "apps".into(),
    };
    app.async_state.sweep.dispatch();
    app.on_sweep_result(SweepResult {
        rows: vec![
            row("left", Standing::Orphaned(ks, OrphanReason::OwnerGone)),
            row("notes", Standing::Unmanaged { created_by: None }),
            row("argo", Standing::Other(Manager::ArgoCd { app: "x".into() })),
        ],
        kinds_scanned: 1,
        ..SweepResult::default()
    });
    let names = |app: &App| -> Vec<String> {
        app.filtered_sweep_rows()
            .iter()
            .map(|r| r.name.clone())
            .collect()
    };
    assert_eq!(
        names(&app),
        ["left", "notes", "argo"],
        ":unmanaged starts on everything Flux doesn't manage, orphans first"
    );

    app.handle_key(make_key(KeyCode::Char('j'))); // on "notes"
    app.handle_key(make_key(KeyCode::Char('u')));
    assert_eq!(app.view_state.sweep_show, SweepShow::Unmanaged);
    assert_eq!(names(&app), ["notes"], "u: unmanaged only, no orphans");
    assert_eq!(
        app.selected_sweep_row().unwrap().name,
        "notes",
        "cursor follows the object"
    );
    assert!(
        app.async_state.sweep.pending().is_none(),
        "no rescan queued"
    );

    app.handle_key(make_key(KeyCode::Char('o')));
    assert_eq!(names(&app), ["left"], "o: orphans only");
    assert_eq!(
        app.selected_sweep_row().unwrap().name,
        "left",
        "hidden: back in range"
    );

    app.handle_key(make_key(KeyCode::Char('a')));
    assert_eq!(names(&app), ["left", "notes", "argo"]);
    assert_eq!(app.selected_sweep_row().unwrap().name, "left");

    // Not on the sweep list (describe opened from it): the keys aren't its.
    app.handle_key(make_key(KeyCode::Enter));
    assert_eq!(app.view_state.current_view, View::ResourceDescribe);
    assert!(!app.sweep_can_switch_show());
}

/// One object's orphans (`O`, `:orphaned <kind>/<name>`) have nothing else
/// to show: `o` / `u` / `a` don't apply.
#[test]
fn per_object_sweeps_have_no_standing_keys() {
    let mut app = create_test_app(false);
    app.config.native_resources = true;
    add_resource(&mut app); // Kustomization flux-system/my-kustomization
    run(&mut app, "orphaned ks/my-kustomization");
    assert_eq!(app.view_state.current_view, View::OwnershipList);
    assert!(!app.sweep_can_switch_show());
    let footer: Vec<_> = app.footer_commands().iter().map(|c| c.key).collect();
    assert!(
        !footer.contains(&"o") && footer.contains(&"Ctrl-r"),
        "{footer:?}"
    );
}

/// Test rows of a mixed-in kind: namespace, name, health.
type TestRows<'a> = &'a [(&'a str, &'a str, crate::kube::object_status::ObjectHealth)];

/// A mixed-in snapshot: each kind with its rows.
fn mixed_snapshot(
    kinds: Vec<(crate::models::kinds::KindSpec, TestRows<'_>)>,
) -> crate::kube::kind_list::MixedSnapshot {
    use crate::kube::kind_list::{KindListSnapshot, KindRow, MixedKind, MixedSnapshot};
    MixedSnapshot {
        kinds: kinds
            .into_iter()
            .map(|(spec, rows)| MixedKind {
                spec,
                snapshot: Some(KindListSnapshot {
                    columns: vec![],
                    rows: rows
                        .iter()
                        .map(|(ns, name, health)| KindRow {
                            labels: Default::default(),
                            annotations: Default::default(),
                            namespace: ns.to_string(),
                            name: name.to_string(),
                            health: *health,
                            message: format!("{health:?} message"),
                            cells: vec![],
                            created: None,
                            ownership: crate::kube::ownership::Ownership::Unmanaged,
                            resolved: None,
                            flux_probe: None,
                            orphan: None,
                        })
                        .collect(),
                    total: rows.len(),
                }),
                error: None,
            })
            .collect(),
    }
}

/// A Flux list with Kubernetes kinds mixed in (#304): the kind filter
/// names them and their watch delivered `rows` (namespace, name, health).
fn mix_in(
    app: &mut App,
    filter: &str,
    spec: crate::models::kinds::KindSpec,
    rows: &[(&str, &str, crate::kube::object_status::ObjectHealth)],
) {
    app.view_state.current_view = View::ResourceList;
    app.view_state.kind_filter = KindFilter::parse(filter).unwrap();
    app.on_mixed_snapshot(mixed_snapshot(vec![(spec, rows)]));
}

/// `:ks,deploy` lists Kustomizations and Deployments in one list, with the
/// shared columns; kstatus health reads as READY.
#[test]
fn a_mixed_list_shows_flux_and_kubernetes_rows_together() {
    use crate::kube::object_status::ObjectHealth;
    let mut app = create_test_app(false);
    add_resource(&mut app); // Kustomization flux-system/my-kustomization
    add_flux(&mut app, "HelmRelease", "podinfo");
    mix_in(
        &mut app,
        "ks,deploy",
        kind("apps", "Deployment", "deployments"),
        &[
            ("flux-system", "web", ObjectHealth::Current),
            ("flux-system", "broken", ObjectHealth::Failed),
        ],
    );
    let rows = app.get_filtered_resources();
    let listed: Vec<_> = rows
        .iter()
        .map(|r| (r.resource_type.as_str(), r.name.as_str(), r.ready))
        .collect();
    assert_eq!(
        listed,
        [
            ("Kustomization", "my-kustomization", Some(true)),
            ("Deployment", "broken", Some(false)),
            ("Deployment", "web", Some(true)),
        ],
        "only the kinds given (no HelmRelease); Flux kinds first, as given"
    );
    assert_eq!(app.view_state.kind_filter.single(), None, "shared columns");
}

/// A mixed list keeps the kstatus word on Kubernetes rows while READY stays
/// the collapsed true/false that `:healthy` relies on (#304). The Flux row
/// keeps its own ready/suspended path.
#[test]
fn mixed_kubernetes_rows_keep_the_kstatus_word_in_status() {
    use crate::kube::object_status::ObjectHealth;
    let mut app = create_test_app(false);
    add_resource(&mut app); // Kustomization flux-system/my-kustomization
    mix_in(
        &mut app,
        "ks,deploy",
        kind("apps", "Deployment", "deployments"),
        &[
            ("flux-system", "rolling", ObjectHealth::InProgress),
            ("flux-system", "broken", ObjectHealth::Failed),
            ("flux-system", "stopping", ObjectHealth::Terminating),
        ],
    );

    let rows = app.get_filtered_resources();
    let by_name = |name: &str| rows.iter().find(|r| r.name == name).unwrap();

    for (name, health) in [
        ("rolling", ObjectHealth::InProgress),
        ("broken", ObjectHealth::Failed),
        ("stopping", ObjectHealth::Terminating),
    ] {
        let row = by_name(name);
        assert_eq!(row.native_health, Some(health), "{name}");
        assert_eq!(row.ready, Some(false), "{name}: READY stays collapsed");
        assert!(!row.is_healthy(), "{name}: :healthy must not include it");
    }

    // The Flux row in the same list still has no kstatus health.
    let kustomization = by_name("my-kustomization");
    assert_eq!(kustomization.native_health, None);
    assert_eq!(kustomization.ready, Some(true));
}

/// Kubernetes rows in a mixed list carry the kind list's MANAGED-BY text
/// (#304): `managed_by_text` from the row's ownership/resolved chain.
#[test]
fn mixed_kubernetes_rows_carry_managed_by() {
    use crate::kube::object_status::ObjectHealth;
    use crate::kube::ownership::{Manager, Ownership};
    use crate::models::FluxResourceKind;

    let mut app = create_test_app(false);
    add_resource(&mut app);
    let rows = [("flux-resources", "web", ObjectHealth::Current)];
    let mut snapshot = mixed_snapshot(vec![(kind("apps", "Deployment", "deployments"), &rows)]);
    let owner = Ownership::Managed(Manager::Flux {
        kind: FluxResourceKind::HelmRelease,
        namespace: "flux-resources".into(),
        name: "podinfo".into(),
    });
    for mixed in &mut snapshot.kinds {
        if let Some(snapshot) = &mut mixed.snapshot {
            for row in &mut snapshot.rows {
                row.ownership = owner.clone();
            }
        }
    }
    app.view_state.current_view = View::ResourceList;
    app.view_state.kind_filter = KindFilter::parse("ks,deploy").unwrap();
    app.on_mixed_snapshot(snapshot);

    let rows = app.get_filtered_resources();
    let deployment = rows.iter().find(|row| row.name == "web").unwrap();
    assert_eq!(deployment.managed_by.as_deref(), Some("Flux hr"));
    assert_eq!(deployment.native_health, Some(ObjectHealth::Current));
}

/// Keys follow the selected row: Flux operations on a Flux row, the
/// kind's (Enter → workload detail, `r` restart, `l` logs) on a Kubernetes
/// row — and describe / YAML open the Kubernetes object.
#[test]
fn mixed_list_keys_follow_the_selected_row() {
    use crate::kube::object_status::ObjectHealth;
    let mut app = create_test_app(false);
    add_resource(&mut app);
    mix_in(
        &mut app,
        "ks,deploy",
        kind("apps", "Deployment", "deployments"),
        &[("flux-system", "web", ObjectHealth::Current)],
    );

    // Row 0: the Kustomization.
    assert!(!app.on_native_row());
    let footer = footer_keys(&app);
    assert!(footer.contains(&("s", "Suspend")) && !footer.iter().any(|(k, _)| *k == "l"));

    // Row 1: the Deployment.
    app.handle_key(make_key(KeyCode::Char('j')));
    assert!(app.on_native_row());
    let footer = footer_keys(&app);
    assert!(
        !footer.iter().any(|(k, _)| *k == "s"),
        "no Flux suspend: {footer:?}"
    );
    assert!(footer.contains(&("r", "Restart")), "{footer:?}");
    assert!(footer.contains(&("l", "Logs")), "{footer:?}");
    assert_eq!(app.view_target(), None, "not a watched Flux resource");
    let target = app.native_view_target().unwrap();
    assert_eq!(
        (
            target.api_version.as_deref(),
            target.kind.as_str(),
            target.name.as_str()
        ),
        (Some("apps/v1"), "Deployment", "web")
    );

    app.handle_key(make_key(KeyCode::Char('r')));
    assert_eq!(
        pending_restart(&app),
        Some(("Deployment".into(), "flux-system".into(), "web".into()))
    );
    app.async_state.confirmation_pending = None;

    app.handle_key(make_key(KeyCode::Enter));
    assert_eq!(app.view_state.current_view, View::WorkloadDetail);
    assert_eq!(
        app.async_state
            .workload
            .pending()
            .map(|k| k.to_key_string()),
        Some("Deployment:flux-system:web".to_string())
    );
    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(
        app.view_state.current_view,
        View::ResourceList,
        "back to the mixed list"
    );
    assert!(app.on_native_row(), "the cursor stayed on the Deployment");
}

/// A Kubernetes kind named like a Flux kind (Crossplane's `Bucket`) shows
/// its group, so it's never taken for — or acted on as — the Flux kind.
#[test]
fn a_kubernetes_kind_named_like_a_flux_kind_keeps_its_group() {
    use crate::kube::object_status::ObjectHealth;
    let mut app = create_test_app(false);
    mix_in(
        &mut app,
        "buckets.s3.aws.upbound.io",
        kind("s3.aws.upbound.io", "Bucket", "buckets"),
        &[("flux-system", "data", ObjectHealth::Current)],
    );
    let rows = app.get_filtered_resources();
    assert_eq!(rows[0].resource_type, "Bucket.s3.aws.upbound.io");
    assert!(app.on_native_row());
    assert!(!footer_keys(&app).iter().any(|(k, _)| *k == "s"));
}

/// The watch runs only for the Flux list: another top-level view stops it,
/// and coming back (or a namespace switch) asks for it again.
#[test]
fn the_mixed_watch_follows_the_flux_list() {
    let mut app = create_test_app(false);
    app.view_state.current_view = View::ResourceList;
    app.view_state.kind_filter = KindFilter::parse("ks,deploy").unwrap();
    // Nothing resolvable yet (no discovery in tests): no watch, and the
    // title says why.
    app.sync_mixed_watch();
    assert!(app.async_state.mixed.key().is_none());
    assert!(
        app.mixed_notice()
            .is_some_and(|n| n.contains("skipped deploy")),
        "{:?}",
        app.mixed_notice()
    );

    // A running watch stops when another top-level view opens.
    app.async_state
        .mixed
        .request(crate::kube::kind_list::MixedRequest { kinds: vec![] });
    run(&mut app, "pulse");
    assert!(
        app.async_state.mixed.key().is_none(),
        "stopped off the Flux list"
    );
}

/// A watch update that inserts a row above the selected Kubernetes row
/// keeps the selection on the same object — it's what restart / delete /
/// edit act on.
#[test]
fn mixed_updates_keep_the_selected_kubernetes_row() {
    use crate::kube::object_status::ObjectHealth::Current;
    let mut app = create_test_app(false);
    add_resource(&mut app);
    let deployments = || kind("apps", "Deployment", "deployments");
    mix_in(
        &mut app,
        "ks,deploy",
        deployments(),
        &[("flux-system", "web", Current)],
    );
    app.view_state.selected_index = 1; // web
    mix_in(
        &mut app,
        "ks,deploy",
        deployments(),
        &[
            ("flux-system", "aaa", Current),
            ("flux-system", "web", Current),
        ],
    );
    let selected = &app.get_filtered_resources()[app.view_state.selected_index];
    assert_eq!(
        selected.name, "web",
        "the insert didn't move the action target"
    );
}

/// Only a Current Kubernetes object is healthy: a rolling Deployment shows
/// under `:unhealthy`, not `:healthy`.
#[test]
fn progressing_kubernetes_rows_are_not_healthy() {
    use crate::kube::object_status::ObjectHealth;
    let mut app = create_test_app(false);
    mix_in(
        &mut app,
        "ks,deploy",
        kind("apps", "Deployment", "deployments"),
        &[
            ("flux-system", "rolling", ObjectHealth::InProgress),
            ("flux-system", "going", ObjectHealth::Terminating),
        ],
    );
    assert!(app.get_filtered_resources().iter().all(|r| !r.is_healthy()));
    run(&mut app, "healthy");
    assert!(app.get_filtered_resources().is_empty());
    run(&mut app, "unhealthy");
    assert_eq!(app.get_filtered_resources().len(), 2);
}

/// A mixed-in kind cut at the row cap says so in the title, with how many
/// of how many it shows.
#[test]
fn truncated_mixed_kinds_are_reported() {
    use crate::kube::object_status::ObjectHealth::Current;
    let mut app = create_test_app(false);
    mix_in(
        &mut app,
        "ks,deploy",
        kind("apps", "Deployment", "deployments"),
        &[("flux-system", "web", Current)],
    );
    let mut snapshot = app.async_state.mixed.result().unwrap().clone();
    snapshot.kinds[0].snapshot.as_mut().unwrap().total = 10_000;
    app.on_mixed_snapshot(snapshot);
    let notice = app.mixed_notice().unwrap_or_default();
    assert!(
        notice.contains("deployments truncated: 1 of 10000"),
        "{notice}"
    );
}

/// A kind set naming a kind discovery hasn't delivered yet (`-c ks,widgets`
/// at startup) is held like a single kind, and parsed again when discovery
/// lands — still unknown, it's reported then.
#[test]
fn kind_sets_typed_during_discovery_wait_for_it() {
    let mut app = create_test_app(false);
    app.view_state.current_view = View::ResourceList;
    app.request_kind_discovery();
    run(&mut app, "ks,zzwidgets");
    assert_eq!(
        app.pending_kind_command.as_ref().map(|p| p.token.as_str()),
        Some("ks,zzwidgets")
    );
    let (message, is_error) = app.ui_state.status_message.clone().unwrap();
    assert!(
        !is_error && message.contains("opens when ready"),
        "{message}"
    );

    // Discovery lands (as the main loop sees it), knowing no such kind.
    let ((), tx) = app.async_state.kind_discovery.dispatch().unwrap();
    tx.send(Ok(Vec::new())).unwrap();
    assert!(app.async_state.kind_discovery.try_recv().is_some());
    app.on_kind_discovery_complete();
    assert!(app.pending_kind_command.is_none());
    let (message, is_error) = app.ui_state.status_message.clone().unwrap();
    assert!(
        is_error && message.contains("Unknown kind 'zzwidgets'"),
        "{message}"
    );
}

/// Two kinds of the same name from different groups (core and Knative
/// `Service`) with same-named objects: each row is its own object — TYPE
/// tells them apart and actions target the right API.
#[test]
fn same_named_kinds_of_two_groups_stay_apart() {
    use crate::kube::object_status::ObjectHealth::Current;
    let mut app = create_test_app(false);
    app.view_state.current_view = View::ResourceList;
    app.view_state.kind_filter = KindFilter::parse("svc,services.serving.knative.dev").unwrap();
    let rows: &[(&str, &str, _)] = &[("apps", "web", Current)];
    app.on_mixed_snapshot(mixed_snapshot(vec![
        (kind("", "Service", "services"), rows),
        (kind("serving.knative.dev", "Service", "services"), rows),
    ]));
    let types: Vec<_> = app
        .get_filtered_resources()
        .iter()
        .map(|r| r.resource_type.clone())
        .collect();
    assert!(types.contains(&"Service".to_string()), "{types:?}");
    assert!(
        types.contains(&"Service.serving.knative.dev".to_string()),
        "{types:?}"
    );

    let knative = types
        .iter()
        .position(|t| t == "Service.serving.knative.dev")
        .unwrap();
    app.view_state.selected_index = knative;
    let target = app.native_view_target().unwrap();
    assert_eq!(
        target.api_version.as_deref(),
        Some("serving.knative.dev/v1")
    );
    let core = types.iter().position(|t| t == "Service").unwrap();
    app.view_state.selected_index = core;
    assert_eq!(
        app.native_view_target().unwrap().api_version.as_deref(),
        Some("v1")
    );
}

/// An update that arrives while describe is open (a row inserted above the
/// selection) doesn't move the selection: Back returns to the same object.
#[test]
fn updates_under_a_nested_view_keep_the_selection() {
    use crate::kube::object_status::ObjectHealth::Current;
    let mut app = create_test_app(false);
    add_resource(&mut app);
    let deployments = || kind("apps", "Deployment", "deployments");
    mix_in(
        &mut app,
        "ks,deploy",
        deployments(),
        &[("flux-system", "web", Current)],
    );
    app.view_state.selected_index = 1; // web
    app.handle_key(make_key(KeyCode::Char('d')));
    assert_eq!(app.view_state.current_view, View::ResourceDescribe);

    app.on_mixed_snapshot(mixed_snapshot(vec![(
        deployments(),
        &[
            ("flux-system", "aaa", Current),
            ("flux-system", "web", Current),
        ],
    )]));
    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(app.view_state.current_view, View::ResourceList);
    let selected = &app.get_filtered_resources()[app.view_state.selected_index];
    assert_eq!(
        selected.name, "web",
        "Back returns to the object, not the index"
    );
}

/// `/label:` and `/ann:` match a mixed list's Kubernetes rows by their own
/// metadata, like Flux rows.
#[test]
fn metadata_filters_match_kubernetes_rows() {
    use crate::kube::object_status::ObjectHealth::Current;
    let mut app = create_test_app(false);
    app.view_state.current_view = View::ResourceList;
    app.view_state.kind_filter = KindFilter::parse("deploy").unwrap();
    let mut snapshot = mixed_snapshot(vec![(
        kind("apps", "Deployment", "deployments"),
        &[("apps", "web", Current), ("apps", "db", Current)],
    )]);
    let rows = &mut snapshot.kinds[0].snapshot.as_mut().unwrap().rows;
    rows[0].labels.insert("app".into(), "web".into());
    rows[0].annotations.insert("team".into(), "payments".into());
    rows[1].labels.insert("app".into(), "db".into());
    app.on_mixed_snapshot(snapshot);
    let names = |app: &App| -> Vec<String> {
        app.get_filtered_resources()
            .iter()
            .map(|r| r.name.clone())
            .collect()
    };

    app.view_state.filter = "label:app=web".into();
    assert_eq!(names(&app), ["web"]);
    app.view_state.filter = "label:app".into();
    assert_eq!(names(&app).len(), 2, "by key");
    app.view_state.filter = "ann:team=pay".into();
    assert_eq!(names(&app), ["web"], "annotation prefix");
    app.view_state.filter = "annotations:team".into();
    assert_eq!(names(&app), ["web"]);
}

// --- App view ------------------------------------------------------------

fn app_request(app: &App) -> Vec<ResourceKey> {
    app.async_state
        .app
        .pending()
        .map(|request| request.roots.clone())
        .expect("an app view was requested")
}

#[test]
fn app_opens_flux_objects_found_by_name_or_namespace() {
    let mut app = create_test_app(false);
    add_resource(&mut app); // Kustomization flux-system/my-kustomization
    app.namespace = None;

    run(&mut app, "app ks/my-kustomization hr/apps/web");
    assert_eq!(app.view_state.current_view, View::AppTree);
    assert_eq!(
        app_request(&app),
        [
            ResourceKey::new("Kustomization", "flux-system", "my-kustomization"),
            ResourceKey::new("HelmRelease", "apps", "web"),
        ],
        "the one watched object of that name, and the namespace given"
    );
    assert_eq!(app.view_state.app_title, "ks/my-kustomization, hr/apps/web");

    run(&mut app, "app ks/other -n team");
    assert_eq!(
        app_request(&app),
        [ResourceKey::new("Kustomization", "team", "other")]
    );

    app.async_state.app.clear();
    run(&mut app, "app gitrepo/flux-system -n flux-system");
    assert!(app.async_state.app.pending().is_none());
    assert!(
        app.ui_state
            .status_message
            .as_ref()
            .is_some_and(|(msg, err)| *err && msg.contains("applies objects"))
    );
}

#[test]
fn a_drills_into_a_flux_objects_app_view_and_back_returns() {
    let mut app = create_test_app(false);
    add_resource(&mut app);
    app.view_state.current_view = View::ResourceList;
    app.view_state.filter = "my-k".to_string();

    app.handle_key(make_key(KeyCode::Char('a')));
    assert_eq!(app.view_state.current_view, View::AppTree);
    assert_eq!(
        app_request(&app),
        [ResourceKey::new(
            "Kustomization",
            "flux-system",
            "my-kustomization"
        )]
    );
    assert!(
        app.view_state.filter.is_empty(),
        "the app view starts unfiltered"
    );

    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(app.view_state.current_view, View::ResourceList);
    assert_eq!(app.view_state.filter, "my-k", "the list's filter is back");
    assert!(app.async_state.app.key().is_none(), "the watch stopped");
}

#[test]
fn an_app_view_opens_without_switching_the_namespace() {
    let mut app = create_test_app(false);
    app.namespace = Some("apps".into());
    app.config.views.insert(
        "shop".into(),
        crate::config::ViewConfig {
            apps: vec!["ks/frontend".into(), "hr/data/redis".into()],
            namespace: Some("flux-system".into()),
            ..Default::default()
        },
    );
    run(&mut app, "shop");
    assert_eq!(app.view_state.current_view, View::AppTree);
    assert_eq!(app.view_state.app_title, "shop");
    assert_eq!(
        app_request(&app),
        [
            ResourceKey::new("Kustomization", "flux-system", "frontend"),
            ResourceKey::new("HelmRelease", "data", "redis"),
        ]
    );
    assert_eq!(
        app.namespace.as_deref(),
        Some("apps"),
        "the session's namespace stays"
    );
}

/// An app view showing a Kustomization, a Deployment under it, and its pod.
fn app_with_tree() -> App {
    use crate::kube::app::{AppRole, AppRow, AppSnapshot};
    use crate::kube::inventory::InventoryEntry;
    use crate::kube::object_status::{ObjectHealth, ObjectStatus};
    let mut app = create_test_app(false);
    run(&mut app, "app ks/flux-system/shop");
    app.async_state.app.dispatch();
    let row = |api_version: &str, kind: &str, name: &str, depth, role| AppRow {
        object: InventoryEntry {
            kind: kind.into(),
            namespace: "apps".into(),
            name: name.into(),
            api_version: api_version.into(),
        },
        depth,
        role,
        status: ObjectStatus::new(ObjectHealth::Current, ""),
    };
    app.on_app_snapshot(AppSnapshot {
        rows: vec![
            row(
                "kustomize.toolkit.fluxcd.io/v1",
                "Kustomization",
                "shop",
                0,
                AppRole::App,
            ),
            row("apps/v1", "Deployment", "web", 1, AppRole::Applied),
            row("v1", "Pod", "web-1", 2, AppRole::Pod),
            row("v1", "Service", "web", 1, AppRole::Applied),
        ],
        ..AppSnapshot::default()
    });
    app
}

#[test]
fn app_rows_open_as_their_objects_and_reach_their_flux_object() {
    let mut app = app_with_tree();
    // The Flux row is a Flux target; Kubernetes rows are native objects.
    assert_eq!(
        app.view_target(),
        Some(ResourceKey::new("Kustomization", "apps", "shop"))
    );
    assert!(app.native_view_target().is_none());

    app.handle_key(make_key(KeyCode::Char('j')));
    app.handle_key(make_key(KeyCode::Char('j')));
    let pod = app.native_view_target().unwrap();
    assert_eq!((pod.kind.as_str(), pod.name.as_str()), ("Pod", "web-1"));
    assert_eq!(
        app.target_flux_manager(),
        Some(ResourceKey::new("Kustomization", "apps", "shop")),
        "a pod's Flux object is its workload's"
    );

    app.handle_key(make_key(KeyCode::Enter));
    assert_eq!(app.view_state.current_view, View::ResourceDescribe);
    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(app.view_state.current_view, View::AppTree);
    assert_eq!(
        app.filtered_app_rows().len(),
        4,
        "kept while describing a row"
    );
}

#[test]
fn app_updates_keep_the_cursor_on_the_same_row() {
    let mut app = app_with_tree();
    app.handle_key(make_key(KeyCode::Char('j')));
    app.handle_key(make_key(KeyCode::Char('j'))); // the pod
    let mut update = app.async_state.app.result().unwrap().clone();
    // A new pod above it: the cursor follows web-1.
    let mut newer = update.rows[2].clone();
    newer.object.name = "web-0".into();
    update.rows.insert(2, newer);
    app.on_app_snapshot(update);
    assert_eq!(app.selected_app_row().unwrap().object.name, "web-1");
}

#[test]
fn app_updates_under_describe_keep_the_row_for_the_way_back() {
    let mut app = app_with_tree();
    app.handle_key(make_key(KeyCode::Char('j')));
    app.handle_key(make_key(KeyCode::Char('j'))); // web-1
    app.handle_key(make_key(KeyCode::Enter));
    assert_eq!(app.view_state.current_view, View::ResourceDescribe);

    // A pod appears above it while describe is open.
    let mut update = app.async_state.app.result().unwrap().clone();
    let mut newer = update.rows[2].clone();
    newer.object.name = "web-0".into();
    update.rows.insert(2, newer);
    app.on_app_snapshot(update.clone());
    // And another update before Back: still the row first selected.
    app.on_app_snapshot(update);

    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(app.view_state.current_view, View::AppTree);
    assert_eq!(app.selected_app_row().unwrap().object.name, "web-1");
}

#[test]
fn app_filter_matches_the_status_shown() {
    use crate::kube::object_status::{ObjectHealth, ObjectStatus};
    let mut app = app_with_tree();
    let mut snapshot = app.async_state.app.result().unwrap().clone();
    snapshot.rows[2].status =
        ObjectStatus::new(ObjectHealth::Failed, "").with_state("CrashLoopBackOff");
    snapshot.rows[1].status = ObjectStatus::new(ObjectHealth::Current, "").with_state("Available");
    app.on_app_snapshot(snapshot);
    let names = |app: &App| {
        app.filtered_app_rows()
            .iter()
            .map(|row| row.object.name.clone())
            .collect::<Vec<_>>()
    };
    app.view_state.filter = "crashloop".into();
    assert_eq!(names(&app), ["web-1"]);
    app.view_state.filter = "available".into();
    assert_eq!(names(&app), ["web"]);
    // The health still matches too.
    app.view_state.filter = "failed".into();
    assert_eq!(names(&app), ["web-1"]);
}

#[test]
fn node_scoped_pod_lists_keep_their_scope_across_back_and_namespace_changes() {
    let mut app = create_test_app(false);
    app.view_state.current_view = View::ResourceList;
    app.open_kind_list(kind("", "Pod", "pods"));
    let mut request = app.async_state.kind_list.key().cloned().unwrap();
    request.node = Some("worker-a".into());
    request.namespace = None;
    app.async_state.kind_list.request(request);
    app.open_kind_list(kind("apps", "Deployment", "deployments"));
    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(
        app.async_state.kind_list.key().unwrap().node.as_deref(),
        Some("worker-a")
    );
    app.namespace = Some("other".into());
    app.refresh_kind_list_namespace();
    let request = app.async_state.kind_list.key().unwrap();
    assert_eq!(request.namespace, None);
    assert_eq!(request.node.as_deref(), Some("worker-a"));
}

#[test]
fn only_core_nodes_offer_the_node_pods_action() {
    let mut app = create_test_app(false);
    app.open_kind_list(kind("example.com", "Node", "nodes"));
    with_rows(&mut app, &[("apps", "custom")]);
    assert!(!app.selected_is_node());
    app.handle_key(make_key(KeyCode::Enter));
    assert_eq!(app.view_state.current_view, View::ResourceDescribe);
    app.open_kind_list(kind("", "Node", "nodes"));
    with_rows(&mut app, &[("", "worker")]);
    assert!(app.selected_is_node());
}

#[test]
fn node_drill_down_returns_to_mixed_view_without_resetting_history() {
    let mut app = create_test_app(false);
    mix_in(
        &mut app,
        "ks,nodes",
        kind("", "Node", "nodes"),
        &[(
            "",
            "worker-a",
            crate::kube::object_status::ObjectHealth::Current,
        )],
    );
    app.namespace = Some("flux-system".into());
    let filter = app.view_state.kind_filter.clone();
    app.view_state.nav_stack.push(NavEntry::View(View::Help));
    app.open_node_pods(kind("", "Pod", "pods"), "worker-a".into());
    let request = app.async_state.kind_list.key().unwrap();
    assert_eq!(request.node.as_deref(), Some("worker-a"));
    assert_eq!(request.namespace, None);
    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(app.view_state.current_view, View::ResourceList);
    assert_eq!(app.view_state.kind_filter, filter);
    assert_eq!(app.view_state.nav_stack, [NavEntry::View(View::Help)]);
}

/// The list fills in as each Flux kind's watcher settles; until all have, the
/// app reports progress, and fresh watchers (a namespace switch) start over.
#[test]
fn sync_progress_counts_settled_kinds_until_all_have() {
    use crate::models::FluxResourceKind;
    let total = FluxResourceKind::ALL.len();
    let mut app = create_test_app(false);
    assert_eq!(
        app.sync_progress(),
        None,
        "nothing to report before connecting"
    );

    app.set_connected();
    assert_eq!(app.sync_progress(), Some((0, total)));
    app.kind_settled("Kustomization".to_string());
    app.kind_settled("Kustomization".to_string()); // once per kind
    assert_eq!(app.sync_progress(), Some((1, total)));

    for kind in FluxResourceKind::ALL {
        app.kind_settled(kind.as_str().to_string());
    }
    assert_eq!(app.sync_progress(), None, "all settled");

    app.switch_namespace(Some("apps".to_string()));
    assert_eq!(
        app.sync_progress(),
        Some((0, total)),
        "new watchers sync again"
    );
}
