//! Agent providers and their models: which are available, probing and caching their
//! model lists, and switching provider.

use super::*;

impl ChatView {
    // Places: projects, environments, extra folders.

    /// Updates the host-configured environments list shown in the environment picker.
    pub fn set_configured_environments(
        &mut self,
        envs: Vec<ConfiguredEnvironment>,
        cx: &mut Context<Self>,
    ) {
        if self.configured_environments.as_ref() != Some(&envs) {
            self.configured_environments = Some(envs);
            cx.notify();
        }
    }

    /// Updates the list of onboarded providers and their models.
    pub fn set_available_providers(
        &mut self,
        mut providers: Vec<ProviderModels>,
        active_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        for incoming in &mut providers {
            if let Some(existing) = self
                .available_providers
                .iter()
                .find(|p| p.id == incoming.id)
                && existing.models.len() > incoming.models.len()
            {
                incoming.models = existing.models.clone();
            }
            if active_id.as_deref() == Some(incoming.id.as_str())
                && self.models.len() > incoming.models.len()
            {
                incoming.models = self.models.clone();
            }
        }
        let same_list = self.available_providers.len() == providers.len()
            && self
                .available_providers
                .iter()
                .zip(&providers)
                .all(|(a, b)| a.id == b.id && a.name == b.name && a.models == b.models);
        if !same_list || self.active_provider_id != active_id {
            let active_changed = self.active_provider_id != active_id;
            self.available_providers = providers;
            self.active_provider_id = active_id.clone();
            if active_changed || self.preview_provider_id.is_none() {
                self.preview_provider_id = active_id;
            }
            self.probe_provider_models(cx);
            cx.notify();
        }
    }

    /// Probes inactive local providers (`Claude` / `Acp`) once in the background so their full
    /// live model lists are ready in the Provider -> Models menu even before switching to them.
    pub(super) fn probe_provider_models(&mut self, cx: &mut Context<Self>) {
        for prov in &self.available_providers {
            if self.active_provider_id.as_deref() == Some(prov.id.as_str()) {
                continue;
            }
            if !matches!(prov.agent.kind, AgentKind::Claude | AgentKind::Acp)
                || !prov.agent.environment.is_local()
            {
                continue;
            }
            if load_cached_provider_models(&prov.agent).is_some() {
                continue;
            }
            if !self.probed_providers.insert(prov.id.clone()) {
                continue;
            }
            let prov_id = prov.id.clone();
            let mut probe_opts = prov.agent.clone();
            probe_opts.mcp_config = None;
            cx.spawn(async move |this, cx| {
                let spawned = cx
                    .background_spawn({
                        let opts = probe_opts.clone();
                        async move { agent::spawn(&opts) }
                    })
                    .await;
                let Ok((process, _events)) = spawned else {
                    return;
                };
                let reply = process.initialize().await;
                process.kill();
                let Ok(Ok(val)) = reply else {
                    return;
                };
                let parsed = parse_initialize_models(&val);
                if parsed.is_empty() {
                    return;
                }
                save_cached_provider_models(&probe_opts, &parsed);
                let _ = this.update(cx, |this, cx| {
                    if let Some(p) = this
                        .available_providers
                        .iter_mut()
                        .find(|p| p.id == prov_id)
                    {
                        p.models = parsed.clone();
                    }
                    if this.active_provider_id.as_deref() == Some(prov_id.as_str()) {
                        this.models = parsed;
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    pub(crate) fn set_preview_provider(&mut self, id: String, cx: &mut Context<Self>) {
        if self.preview_provider_id.as_deref() != Some(&id) {
            self.preview_provider_id = Some(id);
            cx.notify();
        }
    }

    /// Whether the user can still switch providers (only before the conversation has started).
    /// Note: ACP and Claude processes emit a `session_id` immediately on startup before any
    /// user message is sent, so we check actual conversation turns/activity rather than `session_id`.
    pub fn can_switch_provider(&self) -> bool {
        !self.resumed_session
            && self.queued.is_empty()
            && self.held.is_empty()
            && !self.transcript.is_busy()
            && !self.transcript.entries().iter().any(|e| {
                matches!(
                    e,
                    Entry::User { .. }
                        | Entry::Text { .. }
                        | Entry::Thinking { .. }
                        | Entry::Tool(_)
                        | Entry::TurnEnd(_)
                )
            })
    }

    /// Switches to `provider_id` + `model_value` before the first message is sent.
    pub fn switch_provider(
        &mut self,
        provider_id: &str,
        model_value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_switch_provider() {
            return;
        }
        let Some(entry) = self
            .available_providers
            .iter()
            .find(|p| p.id == provider_id)
            .cloned()
        else {
            return;
        };
        self.active_provider_id = Some(entry.id.clone());
        self.preview_provider_id = Some(entry.id.clone());
        let mut agent = entry.agent;
        agent.model = if model_value == "default" || model_value.is_empty() {
            None
        } else {
            Some(model_value.to_string())
        };
        self.set_agent(agent, window, cx);
        if !entry.models.is_empty() {
            self.models = entry.models;
        }
        self.model = (!model_value.is_empty()).then(|| model_value.to_string());
        cx.emit(ChatEvent::ProviderSelected(entry.id));
        cx.notify();
    }
}

pub(super) fn parse_initialize_models(reply: &Value) -> Vec<ModelChoice> {
    let get = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    reply
        .get("models")
        .and_then(Value::as_array)
        .map(|models| {
            models
                .iter()
                .map(|m| ModelChoice {
                    value: get(m, "value"),
                    display_name: get(m, "displayName"),
                    description: get(m, "description"),
                    resolved: m
                        .get("resolvedModel")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    efforts: m
                        .get("supportedEffortLevels")
                        .and_then(Value::as_array)
                        .map(|a| {
                            a.iter()
                                .filter_map(|e| e.as_str().map(str::to_string))
                                .collect()
                        })
                        .unwrap_or_default(),
                })
                .filter(|m| !m.value.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

pub(super) fn provider_models_cache_path() -> Option<PathBuf> {
    crate::chat_core::env::home().map(|h| h.join(".bellona").join("provider_models_cache.json"))
}

pub(super) fn provider_models_cache_key(agent: &AgentOptions) -> Option<String> {
    if !matches!(agent.kind, AgentKind::Claude | AgentKind::Acp) {
        return None;
    }
    let prog = agent
        .program
        .as_ref()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    Some(format!("{:?}:{prog}", agent.kind))
}

pub(super) fn provider_models_memory_cache()
-> &'static std::sync::Mutex<HashMap<String, Vec<ModelChoice>>> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<HashMap<String, Vec<ModelChoice>>>> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(|| {
        let initial = provider_models_cache_path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|raw| serde_json::from_str::<HashMap<String, Vec<ModelChoice>>>(&raw).ok())
            .unwrap_or_default();
        std::sync::Mutex::new(initial)
    })
}

pub(super) fn load_cached_provider_models(agent: &AgentOptions) -> Option<Vec<ModelChoice>> {
    let key = provider_models_cache_key(agent)?;
    let guard = provider_models_memory_cache().lock().ok()?;
    guard.get(&key).filter(|m| !m.is_empty()).cloned()
}

pub(super) fn save_cached_provider_models(agent: &AgentOptions, models: &[ModelChoice]) {
    if models.is_empty() {
        return;
    }
    let Some(key) = provider_models_cache_key(agent) else {
        return;
    };
    let snapshot = {
        let Ok(mut guard) = provider_models_memory_cache().lock() else {
            return;
        };
        if guard.get(&key).is_some_and(|existing| existing == models) {
            return;
        }
        guard.insert(key, models.to_vec());
        guard.clone()
    };
    if let Some(path) = provider_models_cache_path() {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(&snapshot) {
            let _ = std::fs::write(path, json);
        }
    }
}

pub fn default_models_for(agent: &AgentOptions) -> Vec<ModelChoice> {
    if let Some(cached) = load_cached_provider_models(agent) {
        return cached;
    }
    let efforts = vec!["low".into(), "medium".into(), "high".into()];
    let choice = |value: &str, display_name: &str, description: &str| ModelChoice {
        value: value.into(),
        display_name: display_name.into(),
        description: description.into(),
        resolved: None,
        efforts: efforts.clone(),
    };
    let prog = agent
        .program
        .as_ref()
        .map(|p| p.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    match agent.kind {
        AgentKind::Claude => vec![
            choice("default", "Default (recommended)", "Claude Code default"),
            choice("sonnet", "Sonnet", "Balanced speed and intelligence"),
            choice("opus", "Opus", "Most capable reasoning"),
            choice("haiku", "Haiku", "Fastest responses"),
        ],
        AgentKind::Codex => {
            let mut models = load_codex_cached_models();
            if models.is_empty() {
                models = vec![
                    choice("default", "Default (recommended)", "Codex default"),
                    choice(
                        "gpt-5.3-codex",
                        "GPT-5.3 Codex",
                        "Latest agentic coding model",
                    ),
                    choice("gpt-5.2-codex", "GPT-5.2 Codex", "Fast coding model"),
                    choice("o3", "o3", "Deep reasoning"),
                ];
            } else {
                models.insert(
                    0,
                    choice("default", "Default (recommended)", "Codex CLI default"),
                );
            }
            models
        }
        AgentKind::Acp
            if prog.contains("gemini") || prog.contains("agy") || prog.contains("antigravity") =>
        {
            vec![
                choice("default", "Default (recommended)", "Agent default"),
                choice(
                    "gemini-2.5-pro",
                    "Gemini 2.5 Pro",
                    "Best reasoning & coding",
                ),
                choice("gemini-2.5-flash", "Gemini 2.5 Flash", "Fast responses"),
            ]
        }
        AgentKind::Acp => vec![choice("default", "Default (recommended)", "Agent default")],
        AgentKind::CodeRabbit | AgentKind::Cli => Vec::new(),
    }
}

/// Reads Codex's live model catalog from `~/.codex/models_cache.json` (populated by Codex CLI/App Server).
pub(super) fn load_codex_cached_models() -> Vec<ModelChoice> {
    let Some(home) = crate::chat_core::env::home() else {
        return Vec::new();
    };
    let path = home.join(".codex").join("models_cache.json");
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(json) = serde_json::from_str::<Value>(&raw) else {
        return Vec::new();
    };
    let Some(items) = json.get("models").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut indexed: Vec<(i64, ModelChoice)> = items
        .iter()
        .filter(|m| m.get("visibility").and_then(Value::as_str) == Some("list"))
        .filter_map(|m| {
            let slug = m.get("slug").and_then(Value::as_str)?.trim().to_string();
            if slug.is_empty() {
                return None;
            }
            let display_name = m
                .get("display_name")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| slug.clone());
            let description = m
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let efforts = m
                .get("supported_reasoning_levels")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|e| e.get("effort").and_then(Value::as_str).map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let priority = m.get("priority").and_then(Value::as_i64).unwrap_or(999);
            Some((
                priority,
                ModelChoice {
                    value: slug,
                    display_name,
                    description,
                    resolved: None,
                    efforts,
                },
            ))
        })
        .collect();
    indexed.sort_by_key(|(prio, _)| *prio);
    indexed.into_iter().map(|(_, m)| m).collect()
}
