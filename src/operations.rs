//! Flux operations module
//!
//! Provides extensible system for performing Flux operations on resources.
//! Operations are implemented as a trait-based system for easy extension.

use crate::models::FluxResourceKind;
use crate::watcher::ResourceInfo;
use anyhow::{Context, Result};
use kube::Api;
use kube::api::{Patch, PatchParams};
use kube::core::DynamicObject;
use serde_json::json;
#[cfg(test)]
use std::collections::HashMap;

use crate::kube::get_api_resource_with_fallback;

/// Helper to get a namespaced API for a resource with version fallback
async fn get_resource_api(
    client: &kube::Client,
    resource_type: &str,
    namespace: &str,
    name: &str,
) -> Result<Api<DynamicObject>> {
    let api_resource = get_api_resource_with_fallback(client, resource_type, namespace, name)
        .await
        .with_context(|| {
            format!(
                "Failed to get API resource for {}/{} in namespace {}",
                resource_type, name, namespace
            )
        })?;
    Ok(Api::namespaced_with(
        client.clone(),
        namespace,
        &api_resource,
    ))
}

/// Helper to check if a resource is suspended.
///
/// Flux Operator resources use the annotation `fluxcd.controlplane.io/reconcile: disabled`
/// instead of spec.suspend — this function checks the correct mechanism for each type.
fn is_resource_suspended(obj: &DynamicObject, resource_type: &str) -> bool {
    use crate::models::FluxResourceKind;
    FluxResourceKind::parse_optional(resource_type)
        .and_then(|kind| {
            let mut obj_json = obj.data.clone();
            if let Some(root) = obj_json.as_object_mut()
                && let Some(annotations) = &obj.metadata.annotations
            {
                let metadata = root.entry("metadata").or_insert_with(|| json!({}));
                if let Some(metadata_obj) = metadata.as_object_mut() {
                    metadata_obj.insert("annotations".to_string(), json!(annotations));
                }
            }
            kind.extract_suspended(&obj_json)
        })
        .unwrap_or_else(|| {
            obj.data
                .get("spec")
                .and_then(|spec| spec.get("suspend"))
                .and_then(|s| s.as_bool())
                .unwrap_or(false)
        })
}

/// Helper to get or create annotations map from a resource
/// The object's annotations. A `DynamicObject` keeps `metadata` apart from
/// `data` — reading `data["metadata"]` (as this once did) always found none.
fn get_annotations(obj: &DynamicObject) -> serde_json::Map<String, serde_json::Value> {
    obj.metadata
        .annotations
        .iter()
        .flatten()
        .map(|(key, value)| (key.clone(), json!(value)))
        .collect()
}

/// Helper to add reconcile annotation to a resource
fn add_reconcile_annotation(annotations: &mut serde_json::Map<String, serde_json::Value>) {
    // RFC 3339 with nanoseconds, `Z`-suffixed.
    let now = format!("{:.9}", jiff::Timestamp::now());
    annotations.insert("reconcile.fluxcd.io/requestedAt".to_string(), json!(now));
}

/// Trait for Flux operations
#[async_trait::async_trait]
pub trait FluxOperation: Send + Sync {
    /// Execute the operation on the given resource
    async fn execute(
        &self,
        client: &kube::Client,
        resource_type: &str,
        namespace: &str,
        name: &str,
    ) -> Result<()>;

    /// Keybinding character for this operation
    fn keybinding(&self) -> char;

    /// Whether this operation requires user confirmation
    fn requires_confirmation(&self) -> bool;

    /// Confirmation message to show to user
    fn confirmation_message(&self, resource: &ResourceInfo) -> String;

    /// Human-readable name for this operation
    fn name(&self) -> &'static str;

    /// Whether this operation applies to a Flux kind.
    fn applies_to(&self, kind: FluxResourceKind) -> bool;

    /// Whether this operation is valid for the given resource type: a Flux
    /// kind it [`applies_to`](Self::applies_to). Dynamically discovered
    /// kinds (#197) are view-only, so no operation applies to them.
    fn is_valid_for(&self, resource_type: &str) -> bool {
        FluxResourceKind::parse_optional(resource_type).is_some_and(|kind| self.applies_to(kind))
    }
}

/// Suspend operation - suspends reconciliation
pub struct SuspendOperation;

#[async_trait::async_trait]
impl FluxOperation for SuspendOperation {
    async fn execute(
        &self,
        client: &kube::Client,
        resource_type: &str,
        namespace: &str,
        name: &str,
    ) -> Result<()> {
        tracing::debug!(
            "Suspending {}/{} in namespace {}",
            resource_type,
            name,
            namespace
        );

        let switch = FluxResourceKind::parse_optional(resource_type)
            .and_then(|kind| kind.suspend_switch())
            .with_context(|| format!("{resource_type} can't be suspended"))?;
        let api = get_resource_api(client, resource_type, namespace, name).await?;
        let patch = switch.patch(true);

        api.patch(name, &PatchParams::default(), &Patch::Merge(patch))
            .await
            .with_context(|| {
                format!(
                    "Failed to suspend {}/{} in namespace {}",
                    resource_type, name, namespace
                )
            })?;

        tracing::info!(
            "Successfully suspended {}/{} in namespace {}",
            resource_type,
            name,
            namespace
        );
        Ok(())
    }

    fn keybinding(&self) -> char {
        's'
    }

    fn requires_confirmation(&self) -> bool {
        false
    }

    fn confirmation_message(&self, resource: &ResourceInfo) -> String {
        format!(
            "Suspend {} {} in {}?",
            resource.resource_type, resource.name, resource.namespace
        )
    }

    fn name(&self) -> &'static str {
        "Suspend"
    }

    fn applies_to(&self, kind: FluxResourceKind) -> bool {
        kind.supports_suspend()
    }
}

/// Resume operation - resumes reconciliation
pub struct ResumeOperation;

#[async_trait::async_trait]
impl FluxOperation for ResumeOperation {
    async fn execute(
        &self,
        client: &kube::Client,
        resource_type: &str,
        namespace: &str,
        name: &str,
    ) -> Result<()> {
        tracing::debug!(
            "Resuming {}/{} in namespace {}",
            resource_type,
            name,
            namespace
        );

        let switch = FluxResourceKind::parse_optional(resource_type)
            .and_then(|kind| kind.suspend_switch())
            .with_context(|| format!("{resource_type} can't be suspended"))?;
        let api = get_resource_api(client, resource_type, namespace, name).await?;
        let patch = switch.patch(false);

        api.patch(name, &PatchParams::default(), &Patch::Merge(patch))
            .await
            .with_context(|| {
                format!(
                    "Failed to resume {}/{} in namespace {}",
                    resource_type, name, namespace
                )
            })?;

        tracing::info!(
            "Successfully resumed {}/{} in namespace {}",
            resource_type,
            name,
            namespace
        );
        Ok(())
    }

    fn keybinding(&self) -> char {
        'r'
    }

    fn requires_confirmation(&self) -> bool {
        false
    }

    fn confirmation_message(&self, resource: &ResourceInfo) -> String {
        format!(
            "Resume {} {} in {}?",
            resource.resource_type, resource.name, resource.namespace
        )
    }

    fn name(&self) -> &'static str {
        "Resume"
    }

    fn applies_to(&self, kind: FluxResourceKind) -> bool {
        kind.supports_suspend()
    }
}

/// Delete operation - deletes a resource
pub struct DeleteOperation;

#[async_trait::async_trait]
impl FluxOperation for DeleteOperation {
    async fn execute(
        &self,
        client: &kube::Client,
        resource_type: &str,
        namespace: &str,
        name: &str,
    ) -> Result<()> {
        use kube::api::DeleteParams;

        tracing::debug!(
            "Deleting {}/{} in namespace {}",
            resource_type,
            name,
            namespace
        );

        let api = get_resource_api(client, resource_type, namespace, name).await?;

        // First, verify the resource exists (like Flux does)
        api.get(name).await.with_context(|| {
            format!(
                "Resource {}/{} not found in namespace {}",
                resource_type, name, namespace
            )
        })?;

        // Then delete it
        api.delete(name, &DeleteParams::default())
            .await
            .with_context(|| {
                format!(
                    "Failed to delete {}/{} in namespace {}",
                    resource_type, name, namespace
                )
            })?;

        tracing::info!(
            "Successfully deleted {}/{} in namespace {}",
            resource_type,
            name,
            namespace
        );
        Ok(())
    }

    fn keybinding(&self) -> char {
        'd'
    }

    fn requires_confirmation(&self) -> bool {
        true
    }

    fn confirmation_message(&self, resource: &ResourceInfo) -> String {
        format!(
            "Delete {} {} in {}? (y/N)",
            resource.resource_type, resource.name, resource.namespace
        )
    }

    fn name(&self) -> &'static str {
        "Delete"
    }

    fn applies_to(&self, _kind: FluxResourceKind) -> bool {
        true
    }
}

/// Reconcile operation - forces reconciliation
pub struct ReconcileOperation;

/// Reconcile with source operation - reconciles source first, then the resource
pub struct ReconcileWithSourceOperation;

#[async_trait::async_trait]
impl FluxOperation for ReconcileOperation {
    async fn execute(
        &self,
        client: &kube::Client,
        resource_type: &str,
        namespace: &str,
        name: &str,
    ) -> Result<()> {
        tracing::debug!(
            "Reconciling {}/{} in namespace {}",
            resource_type,
            name,
            namespace
        );

        let api = get_resource_api(client, resource_type, namespace, name).await?;

        // First, get the resource to verify it exists and get current state
        let obj = api.get(name).await.with_context(|| {
            format!(
                "Resource {}/{} not found in namespace {}",
                resource_type, name, namespace
            )
        })?;

        // Check if resource is suspended (like Flux does)
        if is_resource_suspended(&obj, resource_type) {
            tracing::warn!(
                "Cannot reconcile suspended resource {}/{} in namespace {}",
                resource_type,
                name,
                namespace
            );
            return Err(anyhow::anyhow!(
                "Cannot reconcile {}/{} in namespace {}: resource is suspended",
                resource_type,
                name,
                namespace
            ));
        }

        // Get current annotations and add reconcile annotation
        let mut annotations = get_annotations(&obj);
        add_reconcile_annotation(&mut annotations);

        // Create merge patch for annotations
        let patch = json!({
            "metadata": {
                "annotations": annotations
            }
        });

        api.patch(name, &PatchParams::default(), &Patch::Merge(patch))
            .await
            .with_context(|| {
                format!(
                    "Failed to reconcile {}/{} in namespace {}",
                    resource_type, name, namespace
                )
            })?;

        tracing::info!(
            "Successfully triggered reconciliation for {}/{} in namespace {}",
            resource_type,
            name,
            namespace
        );
        Ok(())
    }

    fn keybinding(&self) -> char {
        'R'
    }

    fn requires_confirmation(&self) -> bool {
        false
    }

    fn confirmation_message(&self, resource: &ResourceInfo) -> String {
        format!(
            "Reconcile {} {} in {}?",
            resource.resource_type, resource.name, resource.namespace
        )
    }

    fn name(&self) -> &'static str {
        "Reconcile"
    }

    fn applies_to(&self, _kind: FluxResourceKind) -> bool {
        true
    }
}

#[async_trait::async_trait]
impl FluxOperation for ReconcileWithSourceOperation {
    async fn execute(
        &self,
        client: &kube::Client,
        resource_type: &str,
        namespace: &str,
        name: &str,
    ) -> Result<()> {
        use crate::models::FluxResourceKind;

        tracing::debug!(
            "Reconciling {}/{} with source in namespace {}",
            resource_type,
            name,
            namespace
        );

        // Only works for Kustomization and HelmRelease
        let kind = FluxResourceKind::parse_optional(resource_type);
        if !kind.is_some_and(|kind| kind.has_source_ref()) {
            return Err(anyhow::anyhow!(
                "Reconcile with source only works for Kustomization and HelmRelease, not {}",
                resource_type
            ));
        }

        let api = get_resource_api(client, resource_type, namespace, name).await?;

        // Get the resource to check if it exists and get sourceRef
        let obj = api.get(name).await.with_context(|| {
            format!(
                "Resource {}/{} not found in namespace {}",
                resource_type, name, namespace
            )
        })?;

        // Check if resource is suspended
        if is_resource_suspended(&obj, resource_type) {
            tracing::warn!(
                "Cannot reconcile suspended resource {}/{} in namespace {}",
                resource_type,
                name,
                namespace
            );
            return Err(anyhow::anyhow!(
                "Cannot reconcile {}/{} in namespace {}: resource is suspended",
                resource_type,
                name,
                namespace
            ));
        }

        // The source it pulls from — the same reading as trace and graph.
        let value = serde_json::to_value(&obj).context("Failed to serialize resource")?;
        let source = kind
            .and_then(|kind| crate::kube::sources::source_ref(kind, &value, namespace))
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "{}/{} in namespace {} has no source",
                    resource_type,
                    name,
                    namespace
                )
            })?;

        // An ExternalArtifact is written by its producer, not reconciled on
        // request: like `flux reconcile --with-source`, reconcile only the
        // object then.
        if FluxResourceKind::parse_optional(&source.resource_type)
            == Some(FluxResourceKind::ExternalArtifact)
        {
            tracing::info!(
                "Source {} is an ExternalArtifact; reconciling {}/{} only",
                source,
                resource_type,
                name
            );
        } else {
            reconcile_source_and_wait(
                client,
                &source.resource_type,
                &source.namespace,
                &source.name,
            )
            .await?;
        }

        // Step 3: Reconcile the Kustomization/HelmRelease
        // Get fresh copy of the resource to ensure we have latest annotations
        let current_obj = api.get(name).await.with_context(|| {
            format!(
                "Failed to refetch {}/{} in namespace {}",
                resource_type, name, namespace
            )
        })?;

        // Get current annotations and add reconcile annotation
        let mut annotations = get_annotations(&current_obj);
        add_reconcile_annotation(&mut annotations);

        let resource_patch = json!({
            "metadata": {
                "annotations": annotations
            }
        });

        api.patch(name, &PatchParams::default(), &Patch::Merge(resource_patch))
            .await
            .with_context(|| {
                format!(
                    "Failed to reconcile {}/{} in namespace {}",
                    resource_type, name, namespace
                )
            })?;

        tracing::info!(
            "Successfully triggered reconciliation for {}/{} with source in namespace {}",
            resource_type,
            name,
            namespace
        );
        Ok(())
    }

    fn keybinding(&self) -> char {
        'W' // Use 'W' for reconcile With source
    }

    fn requires_confirmation(&self) -> bool {
        false
    }

    fn confirmation_message(&self, resource: &ResourceInfo) -> String {
        format!(
            "Reconcile {} {} with source in {}?",
            resource.resource_type, resource.name, resource.namespace
        )
    }

    fn name(&self) -> &'static str {
        "Reconcile with Source"
    }

    fn applies_to(&self, kind: FluxResourceKind) -> bool {
        kind.has_source_ref()
    }
}

/// Steps 1–2 of reconcile-with-source: request a reconcile of the source
/// and wait briefly for the controller to handle it.
async fn reconcile_source_and_wait(
    client: &kube::Client,
    source_kind: &str,
    source_namespace: &str,
    source_name: &str,
) -> Result<()> {
    tracing::debug!(
        "Found source reference: {}/{} in namespace {}",
        source_kind,
        source_name,
        source_namespace
    );

    // Step 1: Reconcile the source first
    let source_api = get_resource_api(client, source_kind, source_namespace, source_name).await?;

    // Get source object
    let source_obj = source_api.get(source_name).await.with_context(|| {
        format!(
            "Failed to fetch source {}/{} in namespace {}",
            source_kind, source_name, source_namespace
        )
    })?;

    // Check if source is suspended
    if is_resource_suspended(&source_obj, source_kind) {
        tracing::warn!(
            "Cannot reconcile: source {}/{} in namespace {} is suspended",
            source_kind,
            source_name,
            source_namespace
        );
        return Err(anyhow::anyhow!(
            "Cannot reconcile: source {}/{} in namespace {} is suspended",
            source_kind,
            source_name,
            source_namespace
        ));
    }

    // Get current annotations and add reconcile annotation to source
    let mut source_annotations = get_annotations(&source_obj);
    add_reconcile_annotation(&mut source_annotations);

    // Patch source with reconcile annotation
    let source_patch = json!({
        "metadata": {
            "annotations": source_annotations
        }
    });
    source_api
        .patch(
            source_name,
            &PatchParams::default(),
            &Patch::Merge(source_patch),
        )
        .await
        .with_context(|| {
            format!(
                "Failed to trigger reconciliation on source {}/{} in namespace {}",
                source_kind, source_name, source_namespace
            )
        })?;

    tracing::info!(
        "Triggered reconciliation on source {}/{} in namespace {}",
        source_kind,
        source_name,
        source_namespace
    );

    // Step 2: Wait for source reconciliation to complete
    // Poll until lastHandledReconcileAt matches our requestedAt
    // Note: We wait a short time to allow the source to start reconciling,
    // but we don't wait for completion - we proceed after a brief delay
    let mut attempts = 0;
    let max_attempts = 10; // 10 seconds max wait (reduced from 60)
    let mut source_reconciled = false;

    loop {
        tokio::time::sleep(tokio::time::Duration::from_secs(1)).await;
        attempts += 1;

        let current_source = match source_api.get(source_name).await {
            Ok(obj) => obj,
            Err(e) => {
                // If we can't fetch the source, log but continue
                tracing::warn!("Failed to fetch source during polling: {}", e);
                break;
            }
        };

        let current_requested_at = current_source
            .metadata
            .annotations
            .as_ref()
            .and_then(|a| a.get("reconcile.fluxcd.io/requestedAt"))
            .map(String::as_str);

        let last_handled = current_source
            .data
            .get("status")
            .and_then(|s| s.get("lastHandledReconcileAt"))
            .and_then(|t| t.as_str());

        // Check if source is ready
        let is_ready = crate::kube::conditions::is_ready(&current_source.data).unwrap_or(false);

        // Check if lastHandledReconcileAt matches requestedAt
        // We check if the requestedAt annotation exists and if lastHandled matches it
        if let Some(requested_at) = current_requested_at
            && let Some(handled_at) = last_handled
        {
            // Compare timestamps - they should match if reconciliation completed
            if handled_at == requested_at {
                source_reconciled = true;
                // Also check if ready, but don't require it if reconciliation completed
                if is_ready {
                    break;
                } else {
                    // Source reconciled but not ready - wait a bit more
                    if attempts >= 5 {
                        // Give up waiting for ready state after 5 seconds
                        tracing::info!(
                            "Source {} reconciled but not ready, proceeding anyway",
                            source_kind
                        );
                        break;
                    }
                }
            }
        }

        // If we've waited long enough, proceed anyway
        // The source reconciliation might take longer, but we'll reconcile the resource
        if attempts >= max_attempts {
            if source_reconciled {
                tracing::info!(
                    "Source {} reconciliation in progress, proceeding with resource reconciliation",
                    source_kind
                );
            } else {
                tracing::warn!(
                    "Timeout waiting for source {} reconciliation, proceeding anyway",
                    source_kind
                );
            }
            break;
        }
    }
    Ok(())
}

/// Apply a full resource YAML via Server Side Apply.
///
/// The YAML must include `metadata.resourceVersion` from the original fetch;
/// the API server will reject (409 Conflict) if the resource was modified
/// between the fetch and this apply, providing optimistic locking.
///
/// Uses `PatchParams::apply("flux9s").force()` so flux9s takes ownership of
/// fields it manages, but if the resource was modified (resourceVersion mismatch)
/// the API server returns 409 before field ownership is checked.
pub async fn apply_object_yaml(
    client: &kube::Client,
    target: &crate::kube::objects::ObjectRef,
    yaml_str: &str,
) -> anyhow::Result<()> {
    use anyhow::Context as _;

    let mut value: serde_json::Value = crate::yaml::from_str(yaml_str)
        .context("Failed to parse edited YAML as valid YAML/JSON")?;

    // Secrets are fetched redacted (objects::fetch_object), so applying an
    // edited copy would overwrite real values with the placeholder.
    if value.get("kind").and_then(|k| k.as_str()) == Some("Secret") {
        anyhow::bail!(
            "Secrets can't be edited in flux9s (their values are redacted) — use kubectl edit"
        );
    }

    // SSA rejects documents that include managedFields — strip it before applying.
    if let Some(meta) = value.get_mut("metadata").and_then(|m| m.as_object_mut()) {
        meta.remove("managedFields");
    }

    let api = crate::kube::objects::object_api(client, target).await?;

    let params = PatchParams::apply("flux9s").force();
    api.patch(&target.name, &params, &Patch::Apply(&value))
        .await
        .map_err(|e| {
            // Surface a user-friendly message for 409 Conflict (concurrent modification)
            let msg = e.to_string();
            if msg.contains("409") || msg.contains("Conflict") {
                anyhow::anyhow!(
                    "Resource was modified by another process — please re-fetch and try again"
                )
            } else {
                anyhow::anyhow!("Failed to apply resource: {}", msg)
            }
        })?;

    tracing::info!("Successfully applied {target} via SSA");
    Ok(())
}

/// Operation registry - holds all available operations
pub struct OperationRegistry {
    operations: Vec<Box<dyn FluxOperation>>,
}

#[cfg(test)]
impl std::fmt::Debug for OperationRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OperationRegistry")
            .field(
                "operations",
                &format!("<{} operations>", self.operations.len()),
            )
            .finish()
    }
}

impl OperationRegistry {
    pub fn new() -> Self {
        let mut registry = Self {
            operations: Vec::new(),
        };

        // Register all operations
        registry.register(Box::new(SuspendOperation));
        registry.register(Box::new(ResumeOperation));
        registry.register(Box::new(DeleteOperation));
        registry.register(Box::new(ReconcileOperation));
        registry.register(Box::new(ReconcileWithSourceOperation));

        registry
    }

    pub fn register(&mut self, operation: Box<dyn FluxOperation>) {
        self.operations.push(operation);
    }

    pub fn get_by_keybinding(&self, key: char) -> Option<&dyn FluxOperation> {
        self.operations
            .iter()
            .find(|op| op.keybinding() == key)
            .map(|op| op.as_ref())
    }
}

impl Default for OperationRegistry {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use crate::kube::fake_api::{FakeCluster, fixtures};

    /// The resources a run patched, as their `plural/name`, in order.
    fn patched(cluster: &FakeCluster) -> Vec<String> {
        cluster
            .writes()
            .into_iter()
            .map(|(method, path)| {
                assert_eq!(method, "PATCH");
                let mut segments = path.rsplit('/');
                let name = segments.next().unwrap_or_default();
                let plural = segments.next().unwrap_or_default();
                format!("{plural}/{name}")
            })
            .collect()
    }

    /// The reconcile request is an RFC 3339 UTC timestamp with nanoseconds,
    /// as `flux reconcile` writes it (it moved from chrono to jiff).
    #[test]
    fn the_reconcile_request_is_an_rfc3339_utc_timestamp() {
        let mut annotations = serde_json::Map::new();
        add_reconcile_annotation(&mut annotations);
        let requested = annotations["reconcile.fluxcd.io/requestedAt"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(requested.ends_with('Z'), "{requested}");
        let fraction = requested.rsplit('.').next().unwrap().trim_end_matches('Z');
        assert_eq!(fraction.len(), 9, "{requested}");
        assert!(requested.parse::<jiff::Timestamp>().is_ok());
    }

    /// `W` on a HelmRelease reconciles the HelmChart helm-controller
    /// generated (as `flux reconcile hr --with-source` does), then the
    /// release. It used to read `spec.sourceRef`, which a HelmRelease
    /// doesn't have, and always failed.
    #[tokio::test]
    async fn reconcile_with_source_reconciles_a_releases_generated_chart_first() {
        let cluster = FakeCluster::new(fixtures::helm_pipeline());
        let started = std::time::Instant::now();
        ReconcileWithSourceOperation
            .execute(&cluster.client(), "HelmRelease", "apps", "web")
            .await
            .unwrap();
        assert_eq!(
            patched(&cluster),
            ["helmcharts/apps-web", "helmreleases/web"]
        );
        // The source reports the reconcile handled on the first poll, so `W`
        // moves on then. It used to read annotations from `data`, never saw
        // the request handled, and always waited out its 10s timeout.
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "waited {:?} for a source that was already reconciled",
            started.elapsed()
        );
    }

    /// An ExternalArtifact is written by its producer, not reconciled on
    /// request: like the flux CLI, only the Kustomization is reconciled.
    #[tokio::test]
    async fn reconcile_with_source_leaves_an_external_artifact_to_its_producer() {
        let cluster = FakeCluster::new(fixtures::external_artifact_pipeline());
        ReconcileWithSourceOperation
            .execute(&cluster.client(), "Kustomization", "team-a", "apps")
            .await
            .unwrap();
        assert_eq!(patched(&cluster), ["kustomizations/apps"]);
    }

    /// A Kustomization's GitRepository is reconciled before it.
    #[tokio::test]
    async fn reconcile_with_source_reconciles_a_kustomizations_repository_first() {
        let cluster = FakeCluster::new(fixtures::external_artifact_pipeline());
        ReconcileWithSourceOperation
            .execute(
                &cluster.client(),
                "Kustomization",
                "flux-system",
                "flux-system",
            )
            .await
            .unwrap();
        assert_eq!(
            patched(&cluster),
            ["gitrepositories/fleet", "kustomizations/flux-system"]
        );
    }

    use super::*;
    use crate::watcher::ResourceInfo;

    #[test]
    fn test_suspend_operation_properties() {
        use crate::models::FluxResourceKind;
        let op = SuspendOperation;

        assert_eq!(op.keybinding(), 's');
        assert_eq!(op.name(), "Suspend");
        assert!(!op.requires_confirmation());

        let resource = ResourceInfo {
            api_group: None,
            native_health: None,
            managed_by: None,
            name: "test-ks".to_string(),
            namespace: "default".to_string(),
            resource_type: FluxResourceKind::Kustomization.as_str().to_string(),
            age: None,
            suspended: None,
            ready: None,
            message: None,
            revision: None,
            labels: HashMap::new(),
            annotations: HashMap::new(),
            last_reconciled: None,
            reconciliation_history: Vec::new(),
        };

        let msg = op.confirmation_message(&resource);
        assert!(msg.contains("Suspend"));
        assert!(msg.contains("test-ks"));
        assert!(msg.contains("default"));
    }

    #[test]
    fn test_resume_operation_properties() {
        let op = ResumeOperation;

        assert_eq!(op.keybinding(), 'r');
        assert_eq!(op.name(), "Resume");
        assert!(!op.requires_confirmation());
    }

    #[test]
    fn test_delete_operation_properties() {
        use crate::models::FluxResourceKind;
        let op = DeleteOperation;

        assert_eq!(op.keybinding(), 'd');
        assert_eq!(op.name(), "Delete");
        assert!(op.requires_confirmation());

        let resource = ResourceInfo {
            api_group: None,
            native_health: None,
            managed_by: None,
            name: "test-resource".to_string(),
            namespace: "flux-system".to_string(),
            resource_type: FluxResourceKind::Kustomization.as_str().to_string(),
            age: None,
            suspended: None,
            ready: None,
            message: None,
            revision: None,
            labels: HashMap::new(),
            annotations: HashMap::new(),
            last_reconciled: None,
            reconciliation_history: Vec::new(),
        };

        let msg = op.confirmation_message(&resource);
        assert!(msg.contains("Delete"));
        assert!(msg.contains("test-resource"));
        assert!(msg.contains("flux-system"));
    }

    #[test]
    fn test_reconcile_operation_properties() {
        let op = ReconcileOperation;

        assert_eq!(op.keybinding(), 'R');
        assert_eq!(op.name(), "Reconcile");
        assert!(!op.requires_confirmation());
    }

    #[test]
    fn test_operation_is_valid_for() {
        let suspend = SuspendOperation;
        let resume = ResumeOperation;
        let delete = DeleteOperation;
        let reconcile = ReconcileOperation;

        use crate::models::FluxResourceKind;

        // Suspend/resume should work for standard Flux resources
        assert!(suspend.is_valid_for(FluxResourceKind::Kustomization.as_str()));
        assert!(suspend.is_valid_for(FluxResourceKind::GitRepository.as_str()));
        assert!(suspend.is_valid_for(FluxResourceKind::HelmRelease.as_str()));
        assert!(resume.is_valid_for(FluxResourceKind::Kustomization.as_str()));
        assert!(resume.is_valid_for(FluxResourceKind::GitRepository.as_str()));
        assert!(resume.is_valid_for(FluxResourceKind::HelmRelease.as_str()));

        // Suspend/resume should also work for Flux Operator resources
        assert!(suspend.is_valid_for(FluxResourceKind::FluxInstance.as_str()));
        assert!(suspend.is_valid_for(FluxResourceKind::ResourceSet.as_str()));
        assert!(suspend.is_valid_for(FluxResourceKind::ResourceSetInputProvider.as_str()));
        assert!(resume.is_valid_for(FluxResourceKind::FluxInstance.as_str()));
        assert!(resume.is_valid_for(FluxResourceKind::ResourceSet.as_str()));
        assert!(resume.is_valid_for(FluxResourceKind::ResourceSetInputProvider.as_str()));

        // Every kind with `spec.suspend` (notification kinds included), and
        // ArtifactGenerator through its reconcile annotation (Flux 2.10)
        for kind in [
            FluxResourceKind::Alert,
            FluxResourceKind::Provider,
            FluxResourceKind::Bucket,
            FluxResourceKind::HelmChart,
            FluxResourceKind::ImageRepository,
            FluxResourceKind::ArtifactGenerator,
        ] {
            assert!(suspend.is_valid_for(kind.as_str()), "{kind}");
            assert!(resume.is_valid_for(kind.as_str()), "{kind}");
        }

        // Nothing to suspend: reports and generated artifacts
        assert!(!suspend.is_valid_for(FluxResourceKind::FluxReport.as_str()));
        assert!(!suspend.is_valid_for(FluxResourceKind::ExternalArtifact.as_str()));
        assert!(!resume.is_valid_for(FluxResourceKind::FluxReport.as_str()));

        // Delete should work for all resources
        assert!(delete.is_valid_for(FluxResourceKind::Kustomization.as_str()));
        assert!(delete.is_valid_for(FluxResourceKind::GitRepository.as_str()));
        assert!(delete.is_valid_for(FluxResourceKind::HelmRelease.as_str()));
        assert!(delete.is_valid_for(FluxResourceKind::Alert.as_str()));
        assert!(delete.is_valid_for(FluxResourceKind::FluxInstance.as_str()));
        assert!(delete.is_valid_for(FluxResourceKind::ResourceSet.as_str()));

        // Reconcile should work for all resources
        assert!(reconcile.is_valid_for(FluxResourceKind::Kustomization.as_str()));
        assert!(reconcile.is_valid_for(FluxResourceKind::GitRepository.as_str()));
        assert!(reconcile.is_valid_for(FluxResourceKind::HelmRelease.as_str()));
        assert!(reconcile.is_valid_for(FluxResourceKind::FluxInstance.as_str()));
        assert!(reconcile.is_valid_for(FluxResourceKind::ResourceSet.as_str()));
        assert!(reconcile.is_valid_for(FluxResourceKind::ResourceSetInputProvider.as_str()));
    }

    #[test]
    fn test_is_resource_suspended_annotation_based() {
        use crate::models::FluxResourceKind;
        use kube::core::DynamicObject;

        let make_rset = |reconcile_value: Option<&str>| -> DynamicObject {
            let annotations = match reconcile_value {
                Some(v) => serde_json::json!({ "fluxcd.controlplane.io/reconcile": v }),
                None => serde_json::json!({}),
            };
            serde_json::from_value(serde_json::json!({
                "apiVersion": "fluxcd.controlplane.io/v1",
                "kind": "ResourceSet",
                "metadata": { "name": "test", "namespace": "default", "annotations": annotations },
                "spec": {}
            }))
            .unwrap()
        };

        let rset = FluxResourceKind::ResourceSet.as_str();
        assert!(is_resource_suspended(&make_rset(Some("disabled")), rset));
        assert!(!is_resource_suspended(&make_rset(Some("enabled")), rset));
        assert!(!is_resource_suspended(&make_rset(None), rset));

        // Same for FluxInstance and ResourceSetInputProvider
        let fi = FluxResourceKind::FluxInstance.as_str();
        assert!(is_resource_suspended(&make_rset(Some("disabled")), fi));
        assert!(!is_resource_suspended(&make_rset(None), fi));

        // Standard Flux resources still use spec.suspend
        let ks_obj: DynamicObject = serde_json::from_value(serde_json::json!({
            "apiVersion": "kustomize.toolkit.fluxcd.io/v1",
            "kind": "Kustomization",
            "metadata": { "name": "test", "namespace": "default" },
            "spec": { "suspend": true }
        }))
        .unwrap();
        assert!(is_resource_suspended(
            &ks_obj,
            FluxResourceKind::Kustomization.as_str()
        ));

        // Standard Flux resource without suspend annotation should not be suspended
        let ks_not_suspended: DynamicObject = serde_json::from_value(serde_json::json!({
            "apiVersion": "kustomize.toolkit.fluxcd.io/v1",
            "kind": "Kustomization",
            "metadata": { "name": "test", "namespace": "default" },
            "spec": { "suspend": false }
        }))
        .unwrap();
        assert!(!is_resource_suspended(
            &ks_not_suspended,
            FluxResourceKind::Kustomization.as_str()
        ));
    }

    #[test]
    fn test_reconcile_with_source_operation_properties() {
        let op = ReconcileWithSourceOperation;

        assert_eq!(op.keybinding(), 'W');
        assert_eq!(op.name(), "Reconcile with Source");
        assert!(!op.requires_confirmation());
    }

    #[test]
    fn test_reconcile_with_source_is_valid_for() {
        let op = ReconcileWithSourceOperation;

        // Should only work for Kustomization and HelmRelease
        assert!(op.is_valid_for(FluxResourceKind::Kustomization.as_str()));
        assert!(op.is_valid_for(FluxResourceKind::HelmRelease.as_str()));

        // Should not work for other resources
        use crate::models::FluxResourceKind;
        assert!(!op.is_valid_for(FluxResourceKind::GitRepository.as_str()));
        assert!(!op.is_valid_for(FluxResourceKind::HelmChart.as_str()));
        assert!(!op.is_valid_for(FluxResourceKind::HelmRepository.as_str()));
        assert!(!op.is_valid_for(FluxResourceKind::OCIRepository.as_str()));
    }

    #[test]
    fn test_reconcile_with_source_confirmation_message() {
        use crate::models::FluxResourceKind;
        let op = ReconcileWithSourceOperation;

        let resource = ResourceInfo {
            api_group: None,
            native_health: None,
            managed_by: None,
            name: "test-kustomization".to_string(),
            namespace: "flux-system".to_string(),
            resource_type: FluxResourceKind::Kustomization.as_str().to_string(),
            age: None,
            suspended: None,
            ready: None,
            message: None,
            revision: None,
            labels: HashMap::new(),
            annotations: HashMap::new(),
            last_reconciled: None,
            reconciliation_history: Vec::new(),
        };

        let msg = op.confirmation_message(&resource);
        assert!(msg.contains("Reconcile"));
        assert!(msg.contains("test-kustomization"));
        assert!(msg.contains("flux-system"));
        assert!(msg.contains("source"));
    }

    #[test]
    fn test_operation_registry() {
        let registry = OperationRegistry::new();

        // Test getting operations by keybinding
        assert!(registry.get_by_keybinding('s').is_some());
        assert!(registry.get_by_keybinding('r').is_some());
        assert!(registry.get_by_keybinding('d').is_some());
        assert!(registry.get_by_keybinding('R').is_some());
        assert!(registry.get_by_keybinding('W').is_some());

        // Test invalid keybinding
        assert!(registry.get_by_keybinding('x').is_none());

        // Test that we get the right operation
        let suspend = registry.get_by_keybinding('s').unwrap();
        assert_eq!(suspend.name(), "Suspend");

        let delete = registry.get_by_keybinding('d').unwrap();
        assert_eq!(delete.name(), "Delete");
        assert!(delete.requires_confirmation());

        let reconcile_with_source = registry.get_by_keybinding('W').unwrap();
        assert_eq!(reconcile_with_source.name(), "Reconcile with Source");
        assert!(!reconcile_with_source.requires_confirmation());
    }

    #[test]
    fn test_apply_resource_yaml_strips_managed_fields_before_parse() {
        // Verify that managedFields is removed from the document before it would
        // be sent to the API server (we test the stripping logic in isolation).
        let yaml_with_managed_fields = r#"
apiVersion: kustomize.toolkit.fluxcd.io/v1
kind: Kustomization
metadata:
  name: my-ks
  namespace: flux-system
  resourceVersion: "12345"
  managedFields:
    - manager: flux
      operation: Apply
spec:
  interval: 5m
"#;

        let mut value: serde_json::Value =
            crate::yaml::from_str(yaml_with_managed_fields).expect("valid yaml");

        // Apply the same stripping logic used in apply_resource_yaml
        if let Some(meta) = value.get_mut("metadata").and_then(|m| m.as_object_mut()) {
            meta.remove("managedFields");
        }

        let meta = value["metadata"].as_object().unwrap();
        assert!(
            meta.get("managedFields").is_none(),
            "managedFields must be stripped before SSA apply"
        );
        // resourceVersion must still be present for optimistic locking
        assert!(
            meta.get("resourceVersion").is_some(),
            "resourceVersion must be preserved for conflict detection"
        );
    }
}
