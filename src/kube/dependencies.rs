//! What a Flux object waits for: the **one** reading of `spec.dependsOn`.
//!
//! Three APIs declare dependencies, with different defaults:
//!
//! - **Kustomization / HelmRelease** (Flux 2.10): `name`, `namespace` and
//!   `readyExpr`, always on an object of the same kind. The Advanced
//!   Dependency Management RFC (fluxcd/flux2#5988, planned for Flux 2.11)
//!   adds `apiVersion`, `kind` and `ready`, so an entry can point at any
//!   resource. Its defaulting rules are applied here already: `kind` defaults
//!   to the declaring object's; a same-kind entry defaults `apiVersion` and
//!   `namespace` to the declaring object's; another kind has no namespace
//!   default (empty is cluster-scoped); `ready` defaults to `true`.
//! - **ResourceSet** (Flux Operator): `apiVersion` and `kind` are required,
//!   `namespace` is taken as written (empty is cluster-scoped) and `ready`
//!   defaults to `false` (existence only), as the operator evaluates it.
//!
//! Entries are read from the raw object, not the generated models: those
//! would drop the RFC's new fields until the CRDs are regenerated.

use serde_json::Value;

use crate::kube::objects::ObjectRef;
use crate::models::FluxResourceKind;
use crate::watcher::ResourceKey;

/// One `spec.dependsOn` entry, with its API's defaults applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dependency {
    /// The object depended on; `namespace` is empty for a cluster-scoped one.
    pub key: ResourceKey,
    /// The Flux kind of the object depended on, when it is one, told by its
    /// API group ([`FluxResourceKind::from_api`]): a same-named kind of
    /// another API (Crossplane's `Bucket`) is not Flux's.
    pub flux_kind: Option<FluxResourceKind>,
    /// The dependency's `apiVersion`; `None` when it is the declaring
    /// object's own API (a same-kind entry that doesn't name one).
    pub api_version: Option<String>,
    /// Whether readiness is checked; `false` is satisfied by existence alone
    /// (and `ready_expr` is not evaluated).
    pub ready: bool,
    /// The CEL expression that decides (or, with Flux's
    /// `AdditiveCELDependencyCheck` gate, adds to) readiness.
    pub ready_expr: Option<String>,
}

impl Dependency {
    /// How to read the dependency: a Flux kind through its version fallback,
    /// any other kind through discovery by its `apiVersion`. `None` when
    /// neither identifies it (a foreign kind with no `apiVersion`).
    pub fn object_ref(&self) -> Option<ObjectRef> {
        let key = &self.key;
        match (self.flux_kind, self.api_version.as_deref()) {
            (Some(kind), _) => Some(ObjectRef {
                kind: kind.as_str().to_string(),
                namespace: key.namespace.clone(),
                name: key.name.clone(),
                api_version: None,
            }),
            (None, Some(api_version)) => Some(ObjectRef::native(
                api_version,
                &key.resource_type,
                &key.namespace,
                &key.name,
            )),
            (None, None) => None,
        }
    }
}

/// The dependencies `obj` (a `kind` in `namespace`) declares, in order.
/// Entries without a name, or a ResourceSet entry without `apiVersion` and
/// `kind`, are skipped; the API server rejects those anyway.
pub fn depends_on(kind: FluxResourceKind, obj: &Value, namespace: &str) -> Vec<Dependency> {
    use FluxResourceKind as K;
    let entries = || {
        obj.pointer("/spec/dependsOn")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
    };
    match kind {
        K::Kustomization | K::HelmRelease => entries()
            .filter_map(|entry| applier_entry(kind, entry, namespace))
            .collect(),
        K::ResourceSet => entries().filter_map(resource_set_entry).collect(),
        K::GitRepository
        | K::OCIRepository
        | K::HelmRepository
        | K::Bucket
        | K::HelmChart
        | K::ExternalArtifact
        | K::ArtifactGenerator
        | K::ImageRepository
        | K::ImagePolicy
        | K::ImageUpdateAutomation
        | K::Alert
        | K::Provider
        | K::Receiver
        | K::ResourceSetInputProvider
        | K::FluxReport
        | K::FluxInstance => Vec::new(),
    }
}

/// A non-empty string field of `entry`.
fn field<'a>(entry: &'a Value, name: &str) -> Option<&'a str> {
    entry
        .get(name)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
}

fn ready_expr(entry: &Value) -> Option<String> {
    field(entry, "readyExpr").map(str::to_string)
}

/// A Kustomization or HelmRelease entry, with the RFC's defaults.
fn applier_entry(own: FluxResourceKind, entry: &Value, namespace: &str) -> Option<Dependency> {
    let name = field(entry, "name")?;
    let api_version = field(entry, "apiVersion");
    let (kind, flux_kind) = match (field(entry, "kind"), api_version) {
        (None, _) => (own.as_str(), Some(own)),
        (Some(kind), Some(api_version)) => (kind, FluxResourceKind::from_api(api_version, kind)),
        // A kind without apiVersion is only valid for the object's own kind
        // (a CRD rule requires apiVersion for any other).
        (Some(kind), None) => (kind, (kind == own.as_str()).then_some(own)),
    };
    let namespace = match field(entry, "namespace") {
        Some(namespace) => namespace,
        None if flux_kind == Some(own) => namespace,
        None => "",
    };
    Some(Dependency {
        key: ResourceKey::new(kind, namespace, name),
        flux_kind,
        api_version: api_version.map(str::to_string),
        ready: entry.get("ready").and_then(Value::as_bool).unwrap_or(true),
        ready_expr: ready_expr(entry),
    })
}

/// A ResourceSet entry, as the Flux Operator evaluates it.
fn resource_set_entry(entry: &Value) -> Option<Dependency> {
    let api_version = field(entry, "apiVersion")?;
    let kind = field(entry, "kind")?;
    Some(Dependency {
        key: ResourceKey::new(
            kind,
            field(entry, "namespace").unwrap_or_default(),
            field(entry, "name")?,
        ),
        flux_kind: FluxResourceKind::from_api(api_version, kind),
        api_version: Some(api_version.to_string()),
        ready: entry.get("ready").and_then(Value::as_bool).unwrap_or(false),
        ready_expr: ready_expr(entry),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn dep(
        kind: &str,
        namespace: &str,
        name: &str,
        api_version: Option<&str>,
        ready: bool,
    ) -> Dependency {
        Dependency {
            key: ResourceKey::new(kind, namespace, name),
            flux_kind: match api_version {
                Some(api_version) => FluxResourceKind::from_api(api_version, kind),
                None => FluxResourceKind::parse_optional(kind),
            },
            api_version: api_version.map(str::to_string),
            ready,
            ready_expr: None,
        }
    }

    #[test]
    fn a_flux_2_10_entry_is_a_same_kind_dependency_in_the_objects_namespace() {
        let ks = json!({"spec": {"dependsOn": [
            {"name": "infra"},
            {"name": "configs", "namespace": "platform"},
        ]}});
        let deps = depends_on(FluxResourceKind::Kustomization, &ks, "apps");
        assert_eq!(
            deps,
            vec![
                dep("Kustomization", "apps", "infra", None, true),
                dep("Kustomization", "platform", "configs", None, true),
            ]
        );
        assert_eq!(deps[0].flux_kind, Some(FluxResourceKind::Kustomization));

        let hr = json!({"spec": {"dependsOn": [{"name": "cert-manager"}]}});
        assert_eq!(
            depends_on(FluxResourceKind::HelmRelease, &hr, "apps"),
            vec![dep("HelmRelease", "apps", "cert-manager", None, true)]
        );
    }

    #[test]
    fn an_rfc_entry_can_point_at_any_kind_with_no_namespace_default() {
        let ks = json!({"spec": {"dependsOn": [
            {"apiVersion": "helm.toolkit.fluxcd.io/v2", "kind": "HelmRelease",
             "name": "cert-manager", "namespace": "cert-manager"},
            {"apiVersion": "apiextensions.k8s.io/v1", "kind": "CustomResourceDefinition",
             "name": "clusterissuers.cert-manager.io", "ready": false},
            {"apiVersion": "cluster.x-k8s.io/v1beta1", "kind": "Cluster", "name": "staging",
             "namespace": "capi", "readyExpr": "dep.status.ready"},
        ]}});
        let deps = depends_on(FluxResourceKind::Kustomization, &ks, "apps");
        assert_eq!(
            deps[0],
            dep(
                "HelmRelease",
                "cert-manager",
                "cert-manager",
                Some("helm.toolkit.fluxcd.io/v2"),
                true
            )
        );
        assert_eq!(deps[0].flux_kind, Some(FluxResourceKind::HelmRelease));
        assert_eq!(deps[1].flux_kind, None);
        assert_eq!(
            deps[1],
            dep(
                "CustomResourceDefinition",
                "",
                "clusterissuers.cert-manager.io",
                Some("apiextensions.k8s.io/v1"),
                false
            ),
            "another kind has no namespace default: empty is cluster-scoped"
        );
        assert_eq!(deps[2].key, ResourceKey::new("Cluster", "capi", "staging"));
        assert_eq!(deps[2].ready_expr.as_deref(), Some("dep.status.ready"));
        assert!(deps[2].ready);
    }

    #[test]
    fn an_explicit_same_kind_entry_keeps_the_objects_namespace() {
        let ks = json!({"spec": {"dependsOn": [
            {"kind": "Kustomization", "name": "infra"},
            {"apiVersion": "kustomize.toolkit.fluxcd.io/v1", "kind": "Kustomization",
             "name": "configs"},
        ]}});
        assert_eq!(
            depends_on(FluxResourceKind::Kustomization, &ks, "apps"),
            vec![
                dep("Kustomization", "apps", "infra", None, true),
                dep(
                    "Kustomization",
                    "apps",
                    "configs",
                    Some("kustomize.toolkit.fluxcd.io/v1"),
                    true
                ),
            ]
        );
    }

    #[test]
    fn a_same_named_kind_of_another_api_is_not_taken_for_flux() {
        let ks = json!({"spec": {"dependsOn": [
            {"apiVersion": "s3.aws.upbound.io/v1beta1", "kind": "Bucket", "name": "assets"},
        ]}});
        let deps = depends_on(FluxResourceKind::Kustomization, &ks, "apps");
        assert_eq!(deps[0].key, ResourceKey::new("Bucket", "", "assets"));
        assert_eq!(deps[0].flux_kind, None);
    }

    #[test]
    fn a_resource_set_checks_existence_unless_ready_and_takes_the_namespace_as_written() {
        let rset = json!({"spec": {"dependsOn": [
            {"apiVersion": "apiextensions.k8s.io/v1", "kind": "CustomResourceDefinition",
             "name": "helmreleases.helm.toolkit.fluxcd.io"},
            {"apiVersion": "fluxcd.controlplane.io/v1", "kind": "ResourceSet",
             "name": "infra", "namespace": "flux-system", "ready": true,
             "readyExpr": "dep.status.conditions.all(c, c.status == 'True')"},
            {"kind": "ResourceSet", "name": "no-api-version"},
        ]}});
        let deps = depends_on(FluxResourceKind::ResourceSet, &rset, "apps");
        assert_eq!(deps.len(), 2, "an entry without apiVersion is skipped");
        assert_eq!(
            deps[0],
            dep(
                "CustomResourceDefinition",
                "",
                "helmreleases.helm.toolkit.fluxcd.io",
                Some("apiextensions.k8s.io/v1"),
                false
            )
        );
        assert_eq!(
            deps[1].key,
            ResourceKey::new("ResourceSet", "flux-system", "infra")
        );
        assert!(deps[1].ready);
        assert!(deps[1].ready_expr.is_some());
    }

    #[test]
    fn kinds_without_depends_on_and_malformed_entries_yield_nothing() {
        let entry = json!({"spec": {"dependsOn": [{"name": "x"}]}});
        assert!(depends_on(FluxResourceKind::GitRepository, &entry, "apps").is_empty());
        let malformed = json!({"spec": {"dependsOn": [{"namespace": "apps"}, {"name": ""}]}});
        assert!(depends_on(FluxResourceKind::Kustomization, &malformed, "apps").is_empty());
        assert!(depends_on(FluxResourceKind::Kustomization, &json!({}), "apps").is_empty());
    }
}
