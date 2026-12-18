pub mod backends;
pub mod broker;
pub mod compressor;
pub mod config_dir;
pub mod discovery;
pub mod hierarchy;
pub mod logging;
pub mod mcp;
pub mod project_config;
pub mod rules;
pub mod sandbox;
pub mod settings;
pub mod state;
pub mod stream;
pub mod worktree;

pub use backends::{
    BackendKind, CodeRabbitBackend, LocalCliBackend, NativeRustBackend, SshHostConfig,
    SshRemoteBackend, WorkerBackend, WorkerEvent, WorkerTaskSpec,
};
pub use broker::{
    CoordinatorRpcEnvelope, CoreEngine, MergeGateOutcome, RpcKind, SpawnWorkerRequest,
    WorkerRunOutcome,
};
pub use compressor::{CompressedOutput, FilterRule, compress_command_output};
pub use project_config::{
    ProjectConfig, ProjectRegistry, RoleNames, RoleSvgPaths, RoutingRule,
    generate_rule_suggestions_streaming, generate_rule_suggestions_streaming_with_binary,
    generate_rule_suggestions_sync,
    restyle_svg_with_ai_streaming, restyle_svg_with_ai_sync, run_provider_cli_in_dir_streaming,
    store_provider_api_key,
};
pub use discovery::{
    AI_DOMAIN_SCAN_PROMPT, DiscoveredDomain, OUTPUT_SCHEMA_INSTRUCTION,
    ai_discover_workspace_domains_streaming, ai_discover_workspace_domains_streaming_with_binary,
    ai_discover_workspace_domains_sync, build_ai_scan_command, parse_ai_scan_output,
    discover_workspace_domains,
};
pub use hierarchy::{AgentRole, Domain, HierarchyBus, HierarchyEvent, WorkerStatus};
pub use mcp::{JsonRpcRequest, JsonRpcResponse, McpServer, McpSocketHandle, bridge_stdio_to_unix};
pub use rules::{LoadedRule, RulesLoader};
pub use sandbox::{GlobGate, generate_macos_seatbelt_profile, grant_temporary_lease};
pub use state::{
    CheckpointRecord, DependencyContractRecord, SandboxDenialRecord, StateStore, WorkerRecord,
};
pub use stream::{AgentStreamEvent, StreamProvider, parse_stream_line};
pub use worktree::{MergeCheckResult, WorktreeDiffStats, WorktreeInfo, WorktreeManager};
