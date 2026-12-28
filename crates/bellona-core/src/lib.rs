pub mod automations;
pub mod backends;
pub mod broker;
pub mod compaction;
pub mod compressor;
pub mod config_dir;
pub mod diff_review;
pub mod discovery;
pub mod gates;
pub mod hierarchy;
pub mod hooks;
pub mod ledger;
pub mod logging;
pub mod mcp;
pub mod mcp_registry;
pub mod migration;
pub mod multi_project;
pub mod orphans;
pub mod permission;
pub mod project_config;
pub mod rules;
pub mod sandbox;
pub mod settings;
pub mod skills;
pub mod state;
pub mod stream;
pub mod worktree;

pub use automations::{
    AutomationRunRecord, AutomationSchedule, ProjectAutomationsFile, ScheduleSpec, cron_matches,
    execute_automation_sync, is_schedule_due, now_epoch_secs,
};
pub use backends::{
    BackendKind, CodeRabbitBackend, LocalCliBackend, NativeRustBackend, SshHostConfig,
    SshRemoteBackend, WorkerBackend, WorkerEvent, WorkerTaskSpec,
};
pub use broker::{
    CoordinatorRpcEnvelope, CoreEngine, MergeGateOutcome, RpcKind, SpawnWorkerRequest,
    WorkerRunOutcome, resolve_backend_from_rules,
};
pub use compaction::{
    CompactionResult, CompactionTurn, SessionContextTracker, compact_conversation,
    estimate_text_tokens, model_context_limit,
};
pub use compressor::{CompressedOutput, FilterRule, compress_command_output};
pub use diff_review::{
    DiffHunk, DiffLine, DiffLineKind, FileDiff, PreMergeGateReport, SideBySideRow,
    discard_worktree_hunk, inspect_worktree_diffs, parse_unified_diff, run_pre_merge_gate_preview,
    stage_worktree_hunk,
};
pub use discovery::{
    AI_DOMAIN_SCAN_PROMPT, DiscoveredDomain, OUTPUT_SCHEMA_INSTRUCTION,
    ai_discover_workspace_domains_streaming, ai_discover_workspace_domains_streaming_with_binary,
    ai_discover_workspace_domains_sync, build_ai_scan_command, discover_workspace_domains,
    parse_ai_scan_output,
};
pub use gates::{
    ApprovalDecision, ApprovalMode, RoleApprovalPolicy, ToolCheckOutcome, agent_command,
    agent_permission_args, apply_approval_decision, evaluate_tool_policy,
};
pub use hierarchy::{AgentRole, Domain, HierarchyBus, HierarchyEvent, WorkerStatus};
pub use hooks::{
    HookContextPayload, HookDefinition, HookPhase, HookRunReport, HooksConfig, run_phase_hooks,
};
pub use ledger::{
    BudgetCheckOutcome, BudgetPolicy, NamedSpend, ProjectSpendSummary, UnitSpendSummary,
    estimate_turn_cost_usd,
};
pub use mcp::{
    JsonRpcRequest, JsonRpcResponse, McpServer, McpSocketHandle, WorkerScope, bridge_stdio_to_unix,
    bridge_stdio_to_unix_as, bridge_stdio_to_unix_named, bridge_stdio_to_unix_role,
    bridge_stdio_to_unix_scoped,
};
pub use mcp_registry::{
    McpServerEntry, build_role_mcp_config_json, discover_mcp_servers, parse_mcp_json_str,
    save_mcp_server_to_file,
};
pub use migration::{
    DetectedMigrationItem, MigrationImportReport, MigrationItemKind, MigrationOrigin,
    import_selected_migration_items, scan_external_agent_configs,
};
pub use multi_project::{
    LinkedWorkspace, MultiProjectRollup, RootOrchestratorConfig, load_multi_project_rollup,
};
pub use project_config::{
    CoordinatorSpec, ProjectConfig, ProjectRegistry, ProjectRule, RoleCapabilityBindings,
    RoleNames, RoleSvgPaths, RoutingRule, generate_rule_suggestions_streaming,
    generate_rule_suggestions_streaming_with_binary, generate_rule_suggestions_sync,
    restyle_svg_prompt, restyle_svg_with_ai_streaming, restyle_svg_with_ai_streaming_with_binary,
    restyle_svg_with_ai_sync, restyled_svg, run_provider_cli_in_dir_streaming,
    store_provider_api_key,
};
pub use rules::{LoadedRule, RulesLoader};
pub use sandbox::{
    GlobGate, generate_macos_seatbelt_profile, grant_temporary_lease, protected_paths_profile,
};
pub use state::{
    CheckpointRecord, CompactionRecord, DecisionGateRecord, DependencyContractRecord, EpicRecord,
    HookLogRecord, SandboxDenialRecord, StateStore, ToolApprovalRecord, WorkerRecord,
    WorkerTimelineRecord,
};
pub use stream::{AgentStreamEvent, StreamProvider, parse_stream_line};
pub use worktree::{MergeCheckResult, WorktreeDiffStats, WorktreeInfo, WorktreeManager};
