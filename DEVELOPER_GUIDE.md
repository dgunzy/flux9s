# Developer Guide

This guide provides comprehensive information for developers working on flux9s, including architecture, design decisions, development workflow, testing, and publishing.

## Table of Contents

- [Project Overview](#project-overview)
- [Architecture](#architecture)
- [Project Structure](#project-structure)
- [Supported Flux Resources](#supported-flux-resources)
- [CRD Generation Workflow](#crd-generation-workflow)
- [Development Workflow](#development-workflow)
- [Adding New Resource Types](#adding-new-resource-types)
- [Testing](#testing)
- [Publishing](#publishing)
- [Design Decisions](#design-decisions)
- [Implementation Status](#implementation-status)

## Project Overview

flux9s is a K9s-inspired terminal UI for monitoring Flux GitOps resources in real-time. It's built in Rust with automated CRD-to-model generation to minimize maintenance overhead.

### Key Features

- **Real-time monitoring** via Kubernetes Watch API
- **Zero-maintenance model updates** from Flux CRDs using automated scripts
- **Familiar K9s-style navigation** and keybindings
- **Extensible architecture** for easy addition of new resource types
- **Comprehensive test suite** for CRD compatibility
- **Trace operation** for viewing resource ownership chains
- **Configuration system** with YAML-based config files
- **Theme support** with customizable skins

### Technology Stack

- **Rust** - Systems programming language
- **kube-rs** - Kubernetes client library
- **kopium** - CRD to Rust model generator
- **ratatui** - Terminal UI framework
- **tokio** - Async runtime
- **serde** - Serialization framework
- **anyhow** - Error handling

## Architecture

### High-Level Architecture

```
┌─────────────────────────────────────────────────────────────┐
│                         flux9s TUI                          │
├─────────────────────────────────────────────────────────────┤
│                                                              │
│  ┌──────────────┐    ┌──────────────┐    ┌──────────────┐  │
│  │   TUI Layer  │◄───│  App State   │◄───│   Watcher    │  │
│  │  (ratatui)   │    │  Management  │    │   (kube-rs)  │  │
│  └──────────────┘    └──────────────┘    └──────────────┘  │
│         │                   │                    │          │
│         │                   │                    │          │
│         ▼                   ▼                    ▼          │
│  ┌──────────────┐    ┌──────────────┐    ┌──────────────┐  │
│  │   Views      │    │  Resource    │    │   Models     │  │
│  │  (header,    │    │   State      │    │  (generated) │  │
│  │   footer,    │    │  (thread-    │    │              │  │
│  │   list,      │    │   safe)      │    │              │  │
│  │   detail,    │    │              │    │              │  │
│  │   trace,     │    │              │    │              │  │
│  │   yaml)      │    │              │    │              │  │
│  └──────────────┘    └──────────────┘    └──────────────┘  │
│                                                              │
│  ┌──────────────┐    ┌──────────────┐                      │
│  │   Config     │    │   Trace      │                      │
│  │   System     │    │   Engine     │                      │
│  └──────────────┘    └──────────────┘                      │
│                                                              │
└─────────────────────────────────────────────────────────────┘
                            │
                            ▼
                  ┌──────────────────┐
                  │  Kubernetes API   │
                  │   (Watch API)    │
                  └──────────────────┘
```

### Component Overview

#### 1. Watcher Module (`src/watcher/`)

Responsible for watching Flux resources via Kubernetes Watch API.

- **`mod.rs`** - Main watcher orchestration, watch event handling, namespace management
- **`resource.rs`** - Re-exports of the generated Flux models (for typed reads)
- **`state.rs`** - Thread-safe resource state management with concurrent access
- **`registry.rs`** - `:` command lookups, read from `FluxResourceKind::aliases`

**Key Design Decisions:**

- Uses `Api::namespaced` for efficiency when namespace is specified
- Falls back to `Api::all` for cluster-wide watching
- Handles CRD absence gracefully (404 errors stop watcher for that resource type)
- Implements error throttling to prevent API spam
- Supports version-agnostic watching for resources with multiple API versions (e.g., OCIRepository)

#### 2. TUI Module (`src/tui/`)

Terminal user interface built with ratatui.

- **`app/`** - Application state and logic (refactored from single file):
  - `core.rs` - Main App struct and core logic
  - `state.rs` - State structures (ViewState, SelectionState, UIState, AsyncOperationState, KubeEventStore)
  - `events.rs` - Event handling and input processing
  - `rendering.rs` - Rendering orchestration
  - `async_task.rs` - Generic `AsyncTask<K, T>`: one type owns the
    request → dispatch → poll lifecycle for every view fetch (YAML, describe,
    trace, graph). Event handlers call `request()`, the main loop calls
    `dispatch()` and spawns the work, then polls `try_recv()` each tick.
  - `async_ops.rs` - Mutating-operation flow (registry validation, status
    message bookkeeping) and the graph result hook
- **`operations.rs`** - Flux operations (suspend, resume, delete, reconcile, reconcile with source)
- **`theme.rs`** - Theme configuration and loading
- **`trace.rs`** - Trace operation orchestration
- **`api.rs`** - API resource fetching with version fallback
- **`commands.rs`** - Command parsing and execution with submenu support
- **`submenu.rs`** - Submenu system (SubmenuItem, SubmenuState, CommandSubmenu trait)
- **`keybindings.rs`** - Keybinding management
- **`constants.rs`** - Application constants
- **`views/`** - View components:
  - `header.rs` - Top bar with namespace and status
  - `footer.rs` - Bottom bar with keybindings and command autocomplete
  - `resource_list.rs` - Main resource list view
  - `detail.rs` - Resource detail view
  - `yaml.rs` - YAML manifest viewer
  - `trace.rs` - Trace view showing resource ownership chains
  - `graph.rs` - Graph visualization view
  - `history.rs` - Reconciliation history view
  - `events.rs` - Live Kubernetes events feed (`:events`)
  - `inventory.rs` - Inventory breakdown for a graph resource group (kind/namespace/name)
  - `confirmation.rs` - Confirmation dialogs
  - `help.rs` - Help screen
  - `splash.rs` - Splash screen
  - `submenu.rs` - Submenu rendering overlay
  - `helpers.rs` - Helper functions
  - `resource_fields.rs` - Resource-specific field extraction

**Key Design Decisions:**

- Non-blocking async operations using `tokio::spawn`
- Modular app structure with separated concerns (state, events, rendering, async)
- Separate scroll offsets for different views
- The Kubernetes events watcher (`ResourceWatcher::watch_kube_events`) has an
  independent lifecycle from the resource watchers: started lazily when the
  events view opens, stopped (and its `KubeEventStore` feed cleared) when the
  view is left, and restarted automatically across namespace/context switches
- Per-view behavior (scroll target, back navigation, classification) lives on
  `impl View` (`src/tui/app/state.rs`) rather than scattered `match` arms
- Dynamic footer wrapping for smaller screens
- Extensible operation system via trait-based design
- Command mode with autocomplete support; `:` commands dispatch through a
  data-driven `COMMAND_TABLE` of `(predicate, handler)` pairs in `events.rs`
- Interactive submenu overlays for command selection
- Graph view separates pure layout/geometry from drawing: node sizing lives on
  `GraphNode::render_width`/`render_height`, and connector routing is computed by
  the `Frame`-free `fanout_routes()` so it can be unit tested
- **Source relationships are read in one place: `kube::sources`**
  (`source_ref` — an exhaustive match over `FluxResourceKind` —
  `producer_ref`, `built_from`, `origin_url`, `is_intermediate`). Trace,
  graph, the app tree (`kube::app::source_refs`), and reconcile-with-source
  all use it; never read `spec.sourceRef` / `chartRef` by hand. It mirrors
  the Flux Operator's `sourceRefOf` / `traceBuiltFrom`.
- Trace follows the Flux Operator: the whole manager chain, then the source
  of the **nearest applier** (the object itself first —
  `nearest_applier_source`), resolved through intermediates (HelmChart),
  with an ExternalArtifact's producer and its `spec.sources`
  (`TraceSource`).
- Graph upstream is the object's own source (`trace::own_source`, drawing
  the intermediates) followed up its lineage (producer → `spec.sources` →
  origin); the Flux manager from its labels is a separate `ManagedBy` node. Upstream
  nodes are laid out in rows ranked by edge distance to the object
  (`upstream_ranks`), so siblings sit side by side and no connector runs
  behind an unrelated node; meeting connectors merge glyphs (`put_glyph`)
- Graph view supports keyboard focus navigation (`j`/`k` move focus, `Enter`
  opens the focused node, `Esc` returns to the graph)

#### 3. Models Module (`src/models/`)

Generated Rust types from Flux CRDs.

- **`_generated/`** - Auto-generated models from kopium (version controlled)
  - `source_controller.rs` - GitRepository, OCIRepository, HelmRepository, Bucket, HelmChart, ExternalArtifact
  - `kustomize_controller.rs` - Kustomization
  - `helm_controller.rs` - HelmRelease
  - `image_reflector_controller.rs` - ImageRepository, ImagePolicy
  - `image_automation_controller.rs` - ImageUpdateAutomation
  - `notification_controller.rs` - Alert, Provider, Receiver
  - `source_watcher.rs` - SourceWatcher resources
  - `flux_operator_*.rs` - Flux Operator resources (ResourceSet, ResourceSetInputProvider, FluxReport, FluxInstance)
- **`flux_resource_kind.rs`** - Centralized enum for all Flux resource kinds
- **`extensions.rs`** - Manual extensions and helper traits

**Key Design Decisions:**

- Generated models are version controlled for reproducible builds
- Models can be regenerated when CRDs update using automated scripts
- Extensions provide common functionality across resource types
- Centralized resource kind enum eliminates hardcoded strings

#### 4. Config Module (`src/config/`)

Configuration management system.

- **`schema.rs`** - Configuration schema definition
- **`loader.rs`** - Configuration loading from files and environment
- **`defaults.rs`** - Default configuration values
- **`paths.rs`** - Configuration file path resolution
- **`theme_loader.rs`** - Theme file loading and parsing

**Key Design Decisions:**

- YAML-based configuration files
- Environment variable overrides
- System-specific configuration directories
- Theme support with external YAML files

#### 5. Trace Module (`src/trace/`)

Resource ownership chain tracing.

- **`core.rs`** - Trace engine implementation
- **`models.rs`** - Trace data structures

**Key Design Decisions:**

- `trace_target(&ObjectRef)` traces **any** object (#266): native objects by
  their `apiVersion` (CRDs and cluster-scoped kinds included), owners by the
  `apiVersion` their owner reference names, Flux kinds by name with version
  fallback. `trace_object(kind, ns, name)` is the by-name wrapper.
- Flux ownership labels are followed first (the same `detect_manager` as the
  MANAGED-BY column), then the **controller** owner reference only (the same
  `controller_owner` MANAGED-BY follows); a Kustomization or HelmRelease ends
  the walk and its source is resolved.
- "Is this Flux" checks the API group as well as the kind name
  (`trace::models::is_flux_kind`, `TraceNode::is_flux`): a Crossplane
  `Bucket` is not a Flux `Bucket`. A node's namespace is the object's own
  (empty for cluster-scoped), never inherited from the dependent.
- `TraceResult::outcome` says where it ended: `Flux`, `Other(Manager)` (Argo
  CD, Helm, a `managed-by` claim — the trace stops there), `Unmanaged`, or
  `OwnerUnreadable` (RBAC, deleted).
- The TUI commits a trace's subject (`selected_resource_key`,
  `native_object`) only when it succeeds: `TraceResponse::Traced` carries the
  object traced, so a failed or ambiguous `:trace` leaves the view untouched.
  `TraceResult::flux_manager()` is the first Flux manager above the object —
  what `g` / `m` open from a trace.
- Hops are capped (`MAX_TRACE_DEPTH`) so an owner-reference cycle can't loop.

#### 6. CLI Module (`src/cli/`)

Command-line interface handling.

- **`commands.rs`** - CLI command parsing and execution
- **`logging.rs`** - Logging configuration

## Project Structure

```
flux9s/
├── .github/
│   └── workflows/              # CI/CD workflows
│       ├── ci.yml              # PR and push testing
│       ├── release.yml          # Release automation
│       ├── prepare-release.yml # Release preparation
│       ├── auto-tag-release.yml # Automatic version tagging
│       └── check-crd-updates.yml  # Weekly CRD update checks
├── crds/                       # Flux CRD files (version controlled)
│   ├── source-controller.crds.yaml
│   ├── kustomize-controller.crds.yaml
│   ├── helm-controller.crds.yaml
│   ├── notification-controller.crds.yaml
│   ├── image-reflector-controller.crds.yaml
│   ├── image-automation-controller.crds.yaml
│   ├── source-watcher.crds.yaml
│   └── flux-operator-*.crds.yaml  # Flux Operator CRDs
├── scripts/                    # Automation scripts
│   ├── fetch-crds.sh          # Download CRDs from GitHub releases
│   ├── generate-models.sh     # Generate Rust models using kopium
│   └── update-flux.sh         # Orchestrate CRD fetch and model generation
├── src/
│   ├── cli/                   # CLI command handling
│   │   ├── commands.rs
│   │   ├── logging.rs
│   │   └── mod.rs
│   ├── config/                # Configuration system
│   │   ├── defaults.rs
│   │   ├── loader.rs
│   │   ├── paths.rs
│   │   ├── schema.rs
│   │   ├── theme_loader.rs
│   │   └── mod.rs
│   ├── kube/                  # Kubernetes client setup
│   │   └── mod.rs
│   ├── models/                # Generated and extended models
│   │   ├── _generated/        # Auto-generated (version controlled)
│   │   │   ├── mod.rs
│   │   │   ├── source_controller.rs
│   │   │   ├── kustomize_controller.rs
│   │   │   ├── helm_controller.rs
│   │   │   ├── image_reflector_controller.rs
│   │   │   ├── image_automation_controller.rs
│   │   │   ├── notification_controller.rs
│   │   │   ├── source_watcher.rs
│   │   │   └── flux_operator_*.rs
│   │   ├── extensions.rs      # Manual extensions
│   │   ├── flux_resource_kind.rs
│   │   └── mod.rs
│   ├── trace/                 # Trace operation
│   │   ├── core.rs
│   │   ├── models.rs
│   │   └── mod.rs
│   ├── tui/                   # Terminal UI
│   │   ├── app/               # Application state and logic (refactored)
│   │   │   ├── mod.rs
│   │   │   ├── core.rs        # App struct and core logic
│   │   │   ├── state.rs       # State structures
│   │   │   ├── events.rs      # Event handling
│   │   │   ├── rendering.rs   # Render orchestration
│   │   │   └── async_ops.rs   # Async operations
│   │   ├── operations.rs      # Flux operations
│   │   ├── theme.rs           # Theme configuration
│   │   ├── trace.rs           # Trace UI integration
│   │   ├── api.rs             # API resource fetching
│   │   ├── commands.rs        # Command parsing with submenu support
│   │   ├── submenu.rs         # Submenu system
│   │   ├── keybindings.rs     # Keybinding management
│   │   ├── constants.rs       # Application constants
│   │   ├── mod.rs
│   │   └── views/             # View components
│   │       ├── mod.rs
│   │       ├── header.rs
│   │       ├── footer.rs
│   │       ├── resource_list.rs
│   │       ├── detail.rs
│   │       ├── yaml.rs
│   │       ├── trace.rs
│   │       ├── graph.rs
│   │       ├── history.rs
│   │       ├── confirmation.rs
│   │       ├── help.rs
│   │       ├── splash.rs
│   │       ├── submenu.rs
│   │       ├── helpers.rs
│   │       └── resource_fields.rs
│   ├── watcher/               # Resource watching
│   │   ├── mod.rs             # Watcher orchestration
│   │   ├── resource.rs        # Resource definitions
│   │   ├── state.rs           # State management
│   │   └── registry.rs        # Command alias lookups
│   ├── lib.rs                 # Library entry point — owns every module
│   └── main.rs                # Binary entry point — thin shim over the library
├── tests/                      # Test suite
│   ├── crd_compatibility.rs   # CRD compatibility tests
│   ├── resource_registry.rs   # Registry tests
│   ├── model_compatibility.rs # Model tests
│   ├── field_extraction.rs    # Field extraction tests
│   ├── unit/                  # Unit test helpers
│   └── README.md
├── examples/                   # Example files
│   └── themes/                # Example theme files
│       ├── dracula.yaml
│       └── solarized-dark.yaml
├── docs/                       # Documentation
│   ├── CONFIGURATION_DESIGN.md
│   ├── CONFIGURATION_IMPLEMENTATION.md
│   ├── THEME_SYSTEM.md
│   ├── TRACE_AND_RECONCILE_IMPROVEMENTS.md
│   ├── VERSION_COMPATIBILITY.md
│   ├── flux-crds.yaml         # Example CRD resources
│   └── images/                # Screenshots
├── Cargo.toml                 # Rust project configuration
├── Cargo.lock                 # Dependency lock file
├── Makefile                   # Build automation
├── manifest.json              # CRD version manifest
├── LICENSE                    # Apache 2.0 License
├── CHANGELOG.md               # Change log
├── README.md                  # User-facing documentation
└── DEVELOPER_GUIDE.md         # This file
```

## Supported Flux Resources

flux9s supports all Flux CD resources from the official Flux controllers and Flux Operator. The definitive list of Flux CRDs and their API versions can be found in the [Flux Operator common types](https://github.com/controlplaneio-fluxcd/flux-operator/blob/main/api/v1/common_types.go#L83-L110).

### Currently Supported Resources

#### Source Controller (`source.toolkit.fluxcd.io`)

- **GitRepository** (v1) - Git repository sources
- **OCIRepository** (v1, v1beta2) - OCI artifact sources
- **HelmRepository** (v1) - Helm chart repositories
- **Bucket** (v1) - S3-compatible bucket sources
- **HelmChart** (v1) - Helm chart artifacts
- **ExternalArtifact** (v1) - External artifact sources

#### Kustomize Controller (`kustomize.toolkit.fluxcd.io`)

- **Kustomization** (v1) - Kustomize-based deployments

#### Helm Controller (`helm.toolkit.fluxcd.io`)

- **HelmRelease** (v2beta2) - Helm release management

#### Image Reflector Controller (`image.toolkit.fluxcd.io`)

- **ImageRepository** (v1) - Container image repositories
- **ImagePolicy** (v1) - Image version policies

#### Image Automation Controller (`image.toolkit.fluxcd.io`)

- **ImageUpdateAutomation** (v1) - Automated image updates

#### Notification Controller (`notification.toolkit.fluxcd.io`)

- **Alert** (v1, falls back to v1beta3/v1beta2) - Alert configurations
- **Provider** (v1, falls back to v1beta3/v1beta2) - Notification providers
- **Receiver** (v1) - Webhook receivers

#### Source Watcher (`source.toolkit.fluxcd.io`)

- SourceWatcher resources

#### Flux Operator (`fluxcd.controlplane.io`)

- **ResourceSet** (v1) - Declarative resource sets
- **ResourceSetInputProvider** (v1) - Input providers for ResourceSets
- **FluxReport** (v1) - Flux installation reports
- **FluxInstance** (v1) - Flux installation instances

## CRD Generation Workflow

flux9s uses an automated workflow to fetch CRDs and generate Rust models. This ensures models stay up-to-date with Flux releases.

### Automated Scripts

The project includes three main scripts in the `scripts/` directory:

1. **`fetch-crds.sh`** - Downloads CRDs from GitHub releases

   - Fetches Flux controller CRDs from official releases
   - Fetches Flux Operator CRDs from the main branch
   - Pins versions for reproducible builds
   - Creates `manifest.json` with version information

2. **`generate-models.sh`** - Generates Rust models using kopium

   - Processes all CRD files in `crds/` directory
   - Splits multi-document YAML files
   - Generates Rust structs with proper derives
   - Handles duplicate prelude modules
   - Creates `mod.rs` for generated modules

3. **`update-flux.sh`** - Orchestrates the full update process
   - Runs `fetch-crds.sh` to download CRDs
   - Runs `generate-models.sh` to generate models
   - Verifies the build compiles successfully

### Workflow Steps

To update CRDs and regenerate models:

```bash
# Run the update script (recommended)
./scripts/update-flux.sh

# Or run steps individually:
./scripts/fetch-crds.sh      # Download CRDs
./scripts/generate-models.sh # Generate models
cargo check                  # Verify build
```

### Version Management

CRD versions are pinned in `scripts/fetch-crds.sh`:

```bash
CONTROLLERS="source-controller:v1.7.3
kustomize-controller:v1.7.2
helm-controller:v1.4.3
notification-controller:v1.7.4
image-reflector-controller:v1.0.3
image-automation-controller:v1.0.3
source-watcher:v2.0.2"
```

Flux Operator CRDs are fetched from the main branch (latest).

### Generated Code Location

Generated models are stored in `src/models/_generated/` and are **version controlled**. This ensures:

- Reproducible builds without requiring kopium
- Easier CI/CD (no need to install kopium in CI)
- Users can build immediately without additional tools

### Clippy Configuration

Generated code has clippy warnings suppressed in `src/models/_generated/mod.rs`:

```rust
#![allow(clippy::all)]
#![allow(unknown_lints)]
#![allow(doc_markdown)]
#![allow(clippy::doc_overindented_list_items)]
```

This ensures only our code is checked by clippy, not generated code.

## Development Workflow

### Prerequisites

- Rust 1.70 or later
- `kopium` (for model generation): `cargo install kopium`
- Access to a Kubernetes cluster with Flux installed (for testing)

### Building

```bash
# Debug build
cargo build

# Release build
cargo build --release
```

### Running

```bash
# Run in debug mode
cargo run

# Run release build
cargo run --release

# Run with specific namespace
cargo run -- --namespace flux-system
```

### Updating CRDs and Models

When Flux CRDs are updated:

1. **Update versions** in `scripts/fetch-crds.sh` if needed
2. **Run update script**:
   ```bash
   ./scripts/update-flux.sh
   ```
3. **Review changes** in `src/models/_generated/`
4. **Run tests** to ensure compatibility:
   ```bash
   cargo test --test crd_compatibility
   cargo test --test model_compatibility
   ```
5. **Commit changes**:
   ```bash
   git add crds/ src/models/_generated/ scripts/fetch-crds.sh manifest.json
   git commit -m "chore: update Flux CRDs to latest versions"
   ```

## Adding New Resource Types

When adding support for a new Flux resource type:

1. **Ensure CRD is fetched** - Add to `scripts/fetch-crds.sh` if needed
2. **Regenerate models** - Run `./scripts/update-flux.sh`
3. **Add one row to the `flux_kinds!` table** (`src/models/flux_resource_kind.rs`):

   ```rust
   YourNewResource => source_controller::YourNewResource, ["yournewresource", "yournewresources", "ynr"];
   ```

   The variant is spelled exactly as the CRD's `kind`. From this row come the
   enum variant, `FluxResourceKind::ALL`, `as_str` / `FromStr`, the `:`
   aliases (and help), and `api_resource()` — group, version, and plural read
   from the generated model's `#[kube(...)]` attributes, so they can't drift
   from the CRD. The watcher (`watch_all`) watches every kind in `ALL` as
   `DynamicObject`s, trying `api_resources()` (current version, then
   `older_api_versions`) until one is served.
4. **Fill in the exhaustive matches** the compiler now flags:
   `older_api_versions`, `supports_suspend`, `owner_label_prefix`, `columns`,
   `extract_fields`, …
5. **Re-export the model** in `src/watcher/resource.rs` if typed reads need it.
6. **Add its row** to `every_kind_reads_its_api_from_the_generated_model`
   (`tests/model_compatibility.rs`).

When a CRD update moves a kind to a new version, that test fails on purpose:
update it and add the previous version to `older_api_versions`, so clusters
on older Flux releases keep working.

## Keys, Footer, and Help (`src/tui/app/actions.rs`)

Input is handled in `src/tui/app/keys.rs`: modal states first (confirmation,
quit prompt, popup, command line, filter, text search), then every other key
goes through the **action table**, `ACTIONS`. An `Action` is data:

- `keys` (Control is the only significant modifier), `when` (view and kind
  capabilities; deny by default), `spec` (`Builtin(fn)` or
  `Operation(key)` → the `FluxOperation` registry with its read-only gate
  and confirmation, or the data-only write `Patch { patch, write }`
  → `App::request_write`: kind filter,
  read-only gate, confirmation, `ObjectAction::Patch`), a `footer` hint, a
  `help` line, and `sets_status`. Workload restart is a `Patch`.
- **Native edit**: `Capabilities::edit` comes from discovery's `patch` verb
  (never Secrets). `e` on a native target runs an `edit_preflight` (fetch +
  `ownership::lookup_manager`, bounded) and `App::edit_warning` words the
  confirmation by manager — Flux (suspended or not), Helm, Argo CD, or a
  controller owner — before the editor opens. Save goes through
  `operations::apply_object_yaml` (SSA, `ObjectRef`).
- Dispatch runs the first action whose key matches and whose `when` holds —
  table order is precedence.
- Footers are per-view layouts of action ids (`view_layout`), filtered by
  `when`, so the footer never advertises a key that does nothing in the
  view. `Relabel` reuses an action under a view-appropriate label ("Scroll"
  vs "Navigate"); `Command` surfaces a `:` command.
- The help overlay's key columns are `help_lines(column)`; its command list
  is `command_help()` from `COMMAND_TABLE` (`command_mode.rs`).
- Tests in `src/tui/app/tests.rs` check that every footer hint runs the
  action it advertises in every view and kind-list context, and that help
  covers the tables.

Popup selections dispatch through `SUBMENU_TABLE` (`submenus.rs`), keyed by
the ids in `tui::commands::submenu_ids`.

## Scrolling (`src/tui/views/scroll.rs`)

- **Keys**: `View::scroll_model` (exhaustive) says how each view scrolls —
  `Offset` (free line scroll, offset from `View::scroll_offset_mut`),
  `Selection` (moves the selected row), `Focus` (graph node focus), or
  `Fixed`. `App::scroll_by` implements j/k, PgUp/PgDn, Ctrl+f/b from it.
- **Rendering**: build a `Viewport` — `Viewport::text(offset, total, visible)`
  clamps a line offset (so handlers may overshoot, e.g. `usize::MAX`);
  `Viewport::list(selected, offset, total, visible)` keeps the selection on
  screen with a margin. Draw `viewport.range()`, then
  `viewport.render_scrollbar(f, area, theme)`: a thumb (`█`, theme accent)
  over the block's right border, sized to the visible share, hidden when
  everything fits.
- A test checks `scroll_model` and `scroll_offset_mut` agree for every view.

## Wrapping Long Text (`src/tui/views/text.rs`)

`text::wrapped(lines)` is a word-wrapping paragraph for anything that can be
wider than the screen — the confirmation dialog, empty/loading states, the
footer's status line. `text::wrapped_height(lines, width)` counts the rows the
same wrap produces (a test checks it against what ratatui draws), so layouts
can reserve space: the footer grows (up to 4 rows) to fit a long status
message instead of cutting it off.

## Back Navigation (`src/tui/app/navigation.rs`)

`Esc` / `Backspace` use one stack, `ViewState::nav_stack` (`NavEntry::View`
or `NavEntry::Kind(spec)` for a kind list). Never write
`current_view = …` for a user-visible transition; use one of three verbs:

- `navigate_to(view)` — drill in (Enter, `d`, `y`, `l`, `g`, …). Pushes the
  current view. Sibling detail views (detail ↔ YAML ↔ describe ↔ trace ↔
  graph) replace each other, so Back returns to the list they came from;
  views opened *from* the graph return to the graph.
- `navigate_root(view)` — a `:` command switching top-level view (`:flux`,
  `:favorites`, `:events`, `:pulse`, a first `:<kind>`). Closes everything
  on the stack; Back then returns to the Flux list.
- `navigate_back()` — pop. Returns `false` at the top (Esc then asks to quit).

Whatever a view holds (log stream, events watch, kind list, workload fetch,
edit state) is released in `leave_view`, an exhaustive match, when the view
is closed — a new `View` variant won't compile until it says what it
releases. Async failures use `back_from(view)` and edit results
`leave_edit()`, which only navigate if that view is still on screen.
`set_view` is a raw setter for tests and initial state.

## Kind Filters and Views (#302)

The Flux list shows a `models::kind_filter::KindFilter`: all kinds, one
(`:ks` — that kind's own columns), several (`:ks,hr` — the unified
columns), or a named view (`views.<name>.kinds` in the config).
`KindFilter::parse` resolves tokens through the kind registry; Kubernetes
kinds go to `native_kinds()` (kept as written until discovery resolves
them).

**Mixed lists (#304)** — `tui/app/mixed.rs`. A filter with Kubernetes kinds
runs one `kube::kind_list::watch_kinds` (a `watch_kind` per kind, merged)
in `AsyncOperationState::mixed`, only for the Flux list: `sync_mixed_watch`
starts / restarts / stops it to match the filter and namespace whenever the
Flux list is (re)entered or either changes, and `leave_view(ResourceList)`
stops it for another top-level view. `get_filtered_resources` appends the
rows as `ResourceInfo`s (`mixed_resources`), so sort / filter / cursor code
is shared. A Kubernetes row sets `ResourceInfo::api_group`; with type,
namespace, and name that's its identity (`mixed::RowId`) — TYPE is display
text, the kind qualified by group when a Flux kind or another listed kind
shares its name. `as_list_row` keeps the kstatus health
(`ResourceInfo::native_health`) for STATUS (`ObjectHealth::label`), but
collapses READY to `health == Current`, so `:healthy` stays honest. It also
fills `ResourceInfo::managed_by` from `managed_by_text(ownership, resolved)`;
Flux rows get theirs from `detect_manager` on the watched object
(kustomize/helm labels). The Flux list adds MANAGED-BY only when
`native_kinds()` is non-empty. Filter entries keep their resolved group and kind
(`NativeKind`), and `KindFilter::adopt_discovered` places entries parsed
before discovery and merges spellings of one kind. Selection survives
updates: by identity on the list, and via `ViewState::mixed_reselect` while
a view opened from it is on top. Per-row behaviour comes from one predicate pair:
`App::on_native_row` (Flux actions and `on_flux_resource` stand aside) and
`App::selected_native_caps` (kind actions' `kind_caps`), plus the
`ResourceList` arms of `native_view_target`, `native_subject`, and
`target_flux_manager`. The footer uses `MIXED_NATIVE_ROW_LAYOUT` on a
Kubernetes row.

- `:` dispatch order (`execute_command`): flux9s commands, then views
  (`App::view_named`, case-insensitive), then comma lists, then kinds.
- `tui::app::view_problems` is the one name/kind check, used at startup,
  by `flux9s config validate`, and after `config set views.*`.
  `App::warn_views_shadowing_discovered_kinds` adds the collisions only
  known after discovery. A new `:` command is covered automatically
  (`command_mode::is_builtin_command` reads `COMMAND_TABLE`).
- `-c` / `--command` (`App::run_startup_command`) runs after
  `set_connected`, so a Kubernetes kind waits for discovery like a typed
  one. `ViewConfig` is a struct so views can grow without breaking
  configs: `namespace` and `sort` (#306) are applied by `App::apply_view`,
  which validates everything before changing anything. A view's namespace
  switches the session namespace like `:ns` — watchers are scoped by
  namespace, so a filter on a narrower watch would show nothing.
  `namespace_arg` is the one reading of `all` / `-A`.
- Sorting (`compare_by_sort_field`) orders kinds by the kind set's order
  (`compare_kinds`, case-insensitive), alphabetical outside a set. In a set
  of several kinds the default order is kind, namespace, name; otherwise
  namespace, kind, name. `-n` goes through `App::open_in_namespace`, which
  validates before its single `switch_namespace` and overrides a view's
  namespace. `models::list_sort::ListSort`
  parses `defaultSort` / view `sort` (`type`, `-age`, `age:desc`).

## App View (`src/kube/app.rs`, `src/tui/app/apps.rs`)

What Flux objects deploy, read from Flux's records instead of configured.
`View::AppTree`; opened by `a` (`App::app_of_selected`, drilled in),
`:app <kind>/<name>…` (`cmd_app`), or a view's `apps` (`apply_view` →
`open_app_view`; the view's `namespace` only places `<kind>/<name>`
entries, it doesn't switch the session namespace).

- **Building the tree** — `kube::app::resolve(request)` walks each root
  depth-first: the Flux object (fetched by kind, so the older-Flux version
  fallback applies), its sources (`source_refs`, pure: a Kustomization's
  `sourceRef`; a HelmRelease's generated chart or `chartRef`), what it
  applied (`kube::inventory::applied_objects`: `status.inventory`, or a
  HelmRelease's release manifest via `helm_release_inventory`, shared with
  the graph), nested app kinds (`is_app_kind` = `FluxResourceKind::can_orphan`)
  expanded to `MAX_DEPTH`, and each `apps/` workload's pods by its selector.
  Every other row's status comes from one `fetch_object_statuses` batch.
  Unreadable objects show their error as status; unreadable inventories or
  pod lists become `AppSnapshot::notes`. Rows are capped at `MAX_ROWS`.
- **Keeping it live** — `kube::live::watch_app` sends the tree, then
  `follow_app` watches every non-pod row by (apiVersion, kind, namespace)
  and each workload's pods by selector. A status change updates the row in
  place. The tree is rebuilt (`AppFollow::Reshape`, debounced) when an
  expanded Flux object's `shape_of` changes (sources, inventory, latest
  release; reconcile timestamps don't count) or is deleted, or a pod
  appears or goes. `AppShape` records what the tree was built from. A watch
  lists before it watches (at start and after a reconnect), and an object
  deleted while it wasn't watching just isn't in that listing — no delete
  event comes — so `Listing` compares each finished listing with what the
  tree expected (`PodSet::pods`, the group's rows) and treats the rest as
  deleted.
- **Rows in the TUI** — Flux rows are Flux targets (`view_target`:
  describe / YAML through the Flux path); Kubernetes rows are native
  (`native_view_target`), and `target_flux_manager` is the nearest Flux row
  above (`app_row_manager`), so `t` / `m` work. The cursor follows its row
  across updates by identity (`apps::RowId`: object, depth, occurrence).
  The watch is kept while a row is open in a nested view and released by
  `leave_app_view` otherwise.

## The Kind Registry (`:<kind>`)

## The Kind Registry (`:<kind>`)

Every `:<kind>` command resolves to a `KindSpec` (`src/models/kinds.rs`) —
kinds are **data**, not code paths. Providers are consulted in precedence
order and the first match wins:

1. **Flux** — built-in `FluxResourceKind`s (static, full capabilities)
2. **Flux-adjacent** — CRDs labeled `part-of=flux` (`models/extra_kinds.rs`)
3. **Discovered** — every other served kind, from API discovery
   (`kube/discovery.rs`, aggregated first, legacy walk as fallback) into the
   global `kinds::catalog()`, refreshed on connect / context switch

Flux and Flux-adjacent specs filter the always-watched Flux list; native
specs open `View::KindList`, backed by `kube/kind_list.rs::watch_kind` (a
`LiveTask` watch that runs only while the list is shown) and rendered as
generic rows from the spec's `Column`s. CRDs get `additionalPrinterColumns`.

Design rules:

- Columns (`Column`), health (`HealthRule`), and capabilities are plain data
  so a config provider can overlay specs later (#277) — don't add fn pointers.
- Capabilities are deny-by-default; only the Flux family grants operations.
  `Capabilities::curated` grants workload/pod actions to well-known native
  kinds (matched on group **and** kind). Kind-list keys are entries in the
  action table (`tui/app/actions.rs`) gated by these capabilities — add an
  action there, never as a separate key arm, so keys and footer can't drift.
- Ownership (`kube/ownership.rs`): Flux/Argo labels are decisive; otherwise
  the controller owner chain wins over Helm annotations (ReplicaSets inherit
  their Deployment's annotations but not its labels) and over the generic
  `managed-by` label (pods inherit it from templates).
- **From an object to its Flux manager (#266):** Managed By is structured —
  `ownership::ManagedBy { text, flux }`, where `flux` is the managing Flux
  object's key, directly or through the owner chain. Kind rows carry it via
  `KindRow::flux_manager()` (from the resolved chain), describe and workload
  detail via `ManagedBy`, the native YAML view via the same background
  resolution as describe, and a native trace via `flux_manager()`.
  `App::target_flux_manager()` (`tui/app/managers.rs`) reads whichever
  applies; the `t` / `g` / `m` actions are gated on it, so the footer offers
  them only once a Flux manager is known. `g` builds the manager's graph with
  a highlight: `trace::locate_in_graph` finds the object, or the first owner
  the graph lists (`ResourceGraph::node_containing` also searches workload /
  resource group entries), and focus starts there.
- **Unmanaged and orphaned (#274):** `kube/standing.rs` judges where an
  object stands — `Standing::{Flux, Orphaned, Other, System, Unmanaged}` —
  on top of `ownership()`. Orphan rule: Flux labels name an owner that is
  gone, or whose `status.inventory` (`<ns>_<name>_<group>_<kind>`) doesn't
  list it (a recorded *empty* inventory counts — Flux writes it whether or
  not it prunes). *Unknown over wrong*: no verdict when the owner is
  unreadable or its API isn't served (only a 404 naming the object means
  gone — `api::is_object_missing`), unsettled (not Ready / reconciling / a
  newer generation than `status.observedGeneration` or the Ready
  condition's), or keeps no inventory; never for objects younger than
  `ORPHAN_GRACE` or Helm hooks, whatever the owner's state, nor for a
  HelmRelease's generated chart source; a FluxInstance
  member needs an explicit `fluxcd.controlplane.io/name` (the operator marks
  its own objects `managed-by: flux-operator` too). Owners are read through
  `FluxOwners` — once per owner, re-read after `OWNER_TTL` — by kind lists
  (MANAGED-BY `orphaned (ks)`, on a timer, since an owner's inventory change
  sends no event for the object) and by `kube/sweep.rs`, which lists every
  catalog kind **metadata only**, skips owned objects and `SKIPPED_KINDS`,
  and applies `ownership` config. Fixtures: `scripts/dev-manifests/simple/ownership.yaml`.
- `nativeResources` is an **opt-in preview** (default `false`; `:native`
  toggles it per session). While off it must leave flux9s exactly Flux-only: no discovery
  (`request_kind_discovery` returns early), empty catalog, no kind watches.
- The catalog belongs to one cluster: it's cleared before every rediscovery.
- Watched objects lack `apiVersion`/`kind` — stamp them before computing
  health (`kind_list::row_for`), or kind-specific kstatus rules are skipped.
- Live coverage: `tests/live_tests.rs` checks discovery (aggregated and legacy
  paths must agree) and a real kind-list watch against the dev clusters
  (`./scripts/dev-clusters.sh ci && just test-live`).

## Adding Submenu Commands

The submenu system allows commands to present interactive selection menus when executed without arguments. This provides a more user-friendly way to select from available options.

### System Architecture

The submenu system consists of:
- **`SubmenuItem`** - Represents a single selectable item with display text and value
- **`SubmenuState`** - Manages submenu state (items, selection, scroll, title, help text)
- **`CommandSubmenu` trait** - Interface for commands that provide submenus
- **Submenu view** (`src/tui/views/submenu.rs`) - Renders the submenu overlay as a centered popup

### Implementation Flow

1. **Define a submenu provider** - Implement the `CommandSubmenu` trait for your command
2. **Register the submenu** - Add to `get_command_submenu()` in `src/tui/commands.rs`
3. **Handle selection** - When a user selects an item, the command is re-executed with the selected value as an argument

### Submenu Navigation

Users navigate submenus using:
- `j` / `k` or `↓` / `↑` - Navigate through options
- `Enter` - Select the highlighted option
- `Esc` - Cancel and close submenu

### Event Handling Priority

The submenu system follows this priority in event handling (see `src/tui/app/events.rs`):
1. Confirmation dialogs (highest priority)
2. Submenu navigation
3. Filter mode
4. Normal command/key handling (lowest priority)

This ensures submenus capture navigation keys when active without interfering with other modes.

### Reference Implementation

See `ContextSubmenu` in `src/tui/commands.rs` for a complete working example of the submenu system.

### Pod and Node list usage

`kube::native_lists` supplies data-driven `Column::Native` fields and wraps the
kind watch with view-scoped metrics tasks. Pod snapshots use `PodKey` (namespace
and name); the workload detail consumes the same identity. A single pod metrics
task consumes identities and node placement from the kind
watch, scrapes each distinct node once per round with bounded concurrency, and
never relists pods. Node usage uses kubelet summaries or NodeMetrics,
with pod request totals as the explicit fallback. A compact typed pod-watch
cache supplies active-pod counts and requests without periodic full pod lists
or serializing Pod objects. The owning `JoinSet` aborts
children when navigation drops the view. `KindListRequest.node` is a server-side
Pod field selector, always across all namespaces; it is retained in the navigation
stack and unaffected by session namespace changes.

Run `cargo build --bin flux9s` then
`python3 scripts/tui-smoke.py --context flux9s-simple` for the real-terminal
smoke test. Add `--metrics-source kubelet` to require measured CPU and memory
usage; CI runs both modes. It uses an isolated tmux server, config, and kubeconfig; it does not
modify the cluster or the user's selected context. The live-tests workflow runs
it on the dev clusters after the Rust live suite. Failures print the terminal.

## Testing

### Running Tests

```bash
# Run all tests
cargo test

# Run unit tests only
cargo test --lib --tests

# Run specific test suite
cargo test --test crd_compatibility
cargo test --test resource_registry
cargo test --test model_compatibility
cargo test --test field_extraction

# Run integration tests
cargo test --test crd_compatibility --test resource_registry --test model_compatibility --test field_extraction
```

### Test Organization

- **Unit Tests** (`src/**/tests`) - Test individual components
- **Integration Tests** (`tests/`) - Test CRD compatibility and cross-component integration

### Test Coverage

- **CRD Compatibility** (`tests/crd_compatibility.rs`) - Ensures status field extraction works with various CRD structures
- **Resource Registry** (`tests/resource_registry.rs`) - Verifies all resource types are registered and have command aliases
- **Model Compatibility** (`tests/model_compatibility.rs`) - Ensures generated models compile and API versions are correct
- **Field Extraction** (`tests/field_extraction.rs`) - Tests resource-specific field extraction
- **Trace / graph / operations** (unit tests in `src/trace/`, `src/operations.rs`) - Run the real trace walk, graph discovery, and writes against `kube::fake_api::FakeCluster`, an in-process API server with canned fixtures

### CI/CD Testing

GitHub Actions automatically runs (`.github/workflows/ci.yml`):

- Formatting checks (`cargo fmt`)
- Linting (`cargo clippy`) with warnings treated as errors
- All test suites
- Build verification

## Publishing

### Publishing to Crates.io

#### Prerequisites

1. Create an account on [crates.io](https://crates.io/users/sign_up)
2. Get your API token from [Account Settings](https://crates.io/me)
3. Add the token to cargo:
   ```bash
   cargo login <your-api-token>
   ```

#### Pre-publishing Checklist

- [ ] Version number updated in `Cargo.toml`
- [ ] All tests pass: `cargo test`
- [ ] Clippy passes: `cargo clippy -- -D warnings`
- [ ] Documentation is up to date
- [ ] README.md is complete
- [ ] LICENSE file exists
- [ ] CHANGELOG.md is updated

#### Publishing Steps

1. **Update version in Cargo.toml**:

   ```toml
   [package]
   version = "0.3.1"  # Increment as needed
   ```

2. **Verify the package**:

   ```bash
   cargo package
   ```

3. **Publish to crates.io**:

   ```bash
   cargo publish
   ```

4. **Verify publication**:
   Visit https://crates.io/crates/flux9s

#### Version Management

Follow [Semantic Versioning](https://semver.org/):

- **MAJOR** - Breaking changes
- **MINOR** - New features, backwards compatible
- **PATCH** - Bug fixes, backwards compatible

### Automated Publishing

The GitHub Actions workflows automate:

- **`.github/workflows/prepare-release.yml`** - Prepares release by updating version
- **`.github/workflows/release.yml`** - Builds binaries for Linux, macOS, Windows and publishes to crates.io
- **`.github/workflows/auto-tag-release.yml`** - Automatically tags releases

To trigger:

1. Update version in `Cargo.toml`
2. Push to main branch
3. Workflows automatically build, test, and publish

### Weekly CRD Updates

The `.github/workflows/check-crd-updates.yml` workflow:

- Runs every Monday at 9 AM UTC
- Checks for latest Flux CRD versions
- Downloads and compares CRDs
- Regenerates models if changed
- Creates a PR if updates are available

## Design Decisions

### Version Control Strategy

**Decision**: Generated models (`_generated/*.rs`) and CRDs (`crds/*.yaml`) are version controlled.

**Rationale**:

- Simplified releases and builds (no kopium dependency for users)
- Reproducible builds
- Easier CI/CD
- Users can build immediately without additional tools

### Namespace Handling

**Decision**: Use `Api::namespaced` when namespace is specified, `Api::all` otherwise.

**Rationale**:

- More efficient than always watching all namespaces
- Reduces API load on large clusters
- Allows efficient namespace switching
- Watchers restart when namespace changes

### Error Handling

**Decision**: Graceful handling of missing CRDs with throttling.

**Rationale**:

- Prevents API spam from 404 errors
- Allows application to work even if some CRDs aren't installed
- Provides better user experience
- Stops watcher immediately on 404 (CRD doesn't exist)

### Operation System

**Decision**: Trait-based extensible operation system.

**Rationale**:

- Easy to add new operations
- Type-safe operation handling
- Consistent operation interface
- Testable operations
- Support for confirmation dialogs

### Testing Strategy

**Decision**: Comprehensive test suite focusing on CRD compatibility.

**Rationale**:

- Catches breaking changes when CRDs update
- Ensures status field extraction works correctly
- Verifies API version consistency
- Provides confidence in updates
- Tests resource registry completeness

### Configuration System

**Decision**: YAML-based configuration with environment variable overrides.

**Rationale**:

- Human-readable configuration
- Easy to edit and version control
- Environment variables for CI/CD
- System-specific configuration directories
- Theme support with external files

## Implementation Status

### Completed Features

- ✅ Real-time resource monitoring via Watch API
- ✅ K9s-inspired TUI with navigation
- ✅ Unified and type-specific resource views
- ✅ Resource operations (suspend, resume, delete, reconcile, reconcile with source)
- ✅ YAML viewing
- ✅ Namespace switching
- ✅ Status indicators
- ✅ Filtering and command mode with autocomplete
- ✅ Comprehensive test suite
- ✅ CI/CD workflows
- ✅ Automated CRD update checking
- ✅ Trace operation for resource ownership chains
- ✅ Configuration system with YAML files
- ✅ Theme support with customizable skins
- ✅ CLI commands for configuration management
- ✅ Support for all Flux controller resources
- ✅ Support for Flux Operator resources
- ✅ Version-agnostic resource watching

### In Progress

- 🔄 Performance optimizations for large clusters
- 🔄 Enhanced error messages and diagnostics

### Planned Enhancements

- ⏳ Custom column configuration
- ⏳ Multiple cluster support
- ⏳ Plugin/extensions system
- ⏳ Resource age and last reconciled columns
- ⏳ Advanced filtering options

## Contributing

Contributions are welcome! Please:

1. Fork the repository
2. Create a feature branch
3. Make your changes
4. Add tests for new functionality
5. Ensure all tests pass (`cargo test`)
6. Run clippy (`cargo clippy -- -D warnings`)
7. Format code (`cargo fmt`)
8. Submit a pull request

### Code Style

- Follow Rust standard formatting (`cargo fmt`)
- Run clippy before submitting (`cargo clippy -- -D warnings`)
- Write tests for new features
- Update documentation as needed
- Add examples to `docs/flux-crds.yaml` for new resource types

## Resources

- [K9s](https://github.com/derailed/k9s) - Inspiration for the UI
- [kube-rs](https://github.com/kube-rs/kube) - Kubernetes client library
- [kopium](https://github.com/kube-rs/kopium) - CRD to Rust model generator
- [ratatui](https://github.com/ratatui-org/ratatui) - Terminal UI framework
- [Flux CD](https://github.com/fluxcd/flux2) - GitOps toolkit
- [Flux Operator](https://github.com/controlplaneio-fluxcd/flux-operator) - Flux installation operator
- [Flux CRD Reference](https://github.com/controlplaneio-fluxcd/flux-operator/blob/main/api/v1/common_types.go#L83-L110) - Definitive list of Flux CRDs and API versions

