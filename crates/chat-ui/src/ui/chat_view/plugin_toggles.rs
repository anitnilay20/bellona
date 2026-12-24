//! Plugins and MCP servers for the chat's agent: listing, turning on or off,
//! reloading and reconnecting.

use super::*;

impl ChatView {
    // Plugins and MCP servers.

    pub(crate) fn refresh_plugins(&mut self, cx: &mut Context<Self>) {
        if (!self.environment.is_local() && self.environment != Environment::Cloud)
            || !self.capabilities().plugins
        {
            self.plugins.clear();
            return;
        }
        let program = self.template.program.clone();
        let vars = self.template.env.clone();
        let cwd = self.cwd.clone();
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_spawn(async move { plugins::list(program.as_deref(), &vars, &cwd) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(found) = found {
                    this.plugins = found;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Asks for the MCP servers' status; asks again while some are still connecting.
    pub(super) fn refresh_mcp(&mut self, attempt: u32, cx: &mut Context<Self>) {
        if !self.capabilities().plugins {
            return;
        }
        let Some(process) = self.process.clone() else {
            return;
        };
        let generation = self.generation;
        let reply = process.mcp_status();
        cx.spawn(async move |this, cx| {
            let Ok(Ok(reply)) = reply.await else { return };
            let again = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return false;
                }
                this.mcp = plugins::parse_mcp(&reply);
                cx.notify();
                this.mcp.iter().any(|m| m.status == "pending")
            });
            if matches!(again, Ok(true)) && attempt < 6 {
                cx.background_executor().timer(Duration::from_secs(3)).await;
                let _ = this.update(cx, |this, cx| this.refresh_mcp(attempt + 1, cx));
            }
        })
        .detach();
    }

    /// Turns a plugin on or off (in the user's Claude Code settings), then reloads plugins
    /// in the running session.
    pub fn set_plugin_enabled(&mut self, id: String, enabled: bool, cx: &mut Context<Self>) {
        let program = self.template.program.clone();
        let vars = self.template.env.clone();
        let cwd = self.cwd.clone();
        if let Some(p) = self.plugins.iter_mut().find(|p| p.id == id) {
            p.enabled = enabled;
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    plugins::set_enabled(program.as_deref(), &vars, &cwd, &id, enabled)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Err(e) = result {
                    this.transcript.push_notice(
                        NoticeKind::Error,
                        format!("Couldn't change the plugin: {e}"),
                    );
                    this.sync_scroller(cx);
                }
                this.refresh_plugins(cx);
                this.reload_plugins(cx);
            });
        })
        .detach();
    }

    pub(super) fn reload_plugins(&mut self, cx: &mut Context<Self>) {
        let Some(process) = self.process.clone() else {
            return;
        };
        let reply = process.reload_plugins();
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(reply)) = reply.await {
                let _ = this.update(cx, |this, cx| {
                    this.apply_initialize(&serde_json::json!({ "commands": reply.get("commands").cloned().unwrap_or_default() }), cx);
                    this.mcp = plugins::parse_mcp(&reply);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn set_mcp_enabled(&mut self, name: String, enabled: bool, cx: &mut Context<Self>) {
        let Some(process) = self.process.clone() else {
            return;
        };
        let reply = process.mcp_toggle(&name, enabled);
        cx.spawn(async move |this, cx| {
            let result = reply.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Err(e)) = result {
                    this.transcript
                        .push_notice(NoticeKind::Error, format!("Couldn't change {name}: {e}"));
                    this.sync_scroller(cx);
                }
                this.refresh_mcp(0, cx);
            });
        })
        .detach();
    }

    pub fn reconnect_mcp(&mut self, name: String, cx: &mut Context<Self>) {
        let Some(process) = self.process.clone() else {
            return;
        };
        if let Some(m) = self.mcp.iter_mut().find(|m| m.name == name) {
            m.status = "pending".into();
        }
        cx.notify();
        let reply = process.mcp_reconnect(&name);
        cx.spawn(async move |this, cx| {
            let result = reply.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Err(e)) = result {
                    this.transcript
                        .push_notice(NoticeKind::Error, format!("Couldn't reconnect {name}: {e}"));
                    this.sync_scroller(cx);
                }
                this.refresh_mcp(0, cx);
            });
        })
        .detach();
    }
}
