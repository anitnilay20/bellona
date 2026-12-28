//! Slash commands and skills: the menu, matching what is typed, and completing it.

use super::*;

impl ChatView {
    // Slash commands.

    /// The whole slash command menu: the chat's own commands, the ones configured for
    /// the agent, the agent's own, then configured skills; the first of each name wins.
    pub(crate) fn menu_commands(&self) -> Vec<CommandInfo> {
        let info = |c: agent::SlashCommand, kind| CommandInfo {
            name: c.name,
            description: c.description,
            argument_hint: c.argument_hint,
            kind,
        };
        let app = |name: &str, description: &str, hint: &str| CommandInfo {
            name: name.into(),
            description: description.into(),
            argument_hint: hint.into(),
            kind: CommandKind::App,
        };
        let mut all = vec![app("clear", "Start a new chat", "")];
        if self.capabilities().models && !self.models.is_empty() {
            all.push(app("model", "Choose the model", "<model>"));
        }
        // A configured command without a prompt is the agent's own, when it has one.
        all.extend(
            self.extra
                .commands()
                .into_iter()
                .filter(|c| {
                    self.extra.expands(&c.name) || !self.commands.iter().any(|a| a.name == c.name)
                })
                .map(|c| info(c, CommandKind::Configured)),
        );
        all.extend(self.commands.iter().cloned());
        all.extend(
            self.extra
                .skills()
                .into_iter()
                .map(|c| info(c, CommandKind::Skill)),
        );
        let mut seen = std::collections::HashSet::new();
        all.retain(|c| seen.insert(c.name.clone()));
        all
    }

    /// Commands matching what's typed (`/` and no space yet), or the models after
    /// `/model `.
    pub(crate) fn matching_commands(&self, cx: &App) -> Vec<CommandInfo> {
        let text = self.composer.read(cx).value();
        let Some(prefix) = text.strip_prefix('/') else {
            return Vec::new();
        };
        if let Some(wanted) = prefix.strip_prefix("model ")
            && !wanted.contains(char::is_whitespace)
            && self.capabilities().models
        {
            let wanted = wanted.to_lowercase();
            return self
                .models
                .iter()
                .filter(|m| {
                    m.value.to_lowercase().contains(&wanted)
                        || m.display_name.to_lowercase().contains(&wanted)
                })
                .take(8)
                .map(|m| CommandInfo {
                    name: format!("model {}", m.value),
                    description: m.display_name.clone(),
                    argument_hint: String::new(),
                    kind: CommandKind::App,
                })
                .collect();
        }
        if prefix.contains(char::is_whitespace) {
            return Vec::new();
        }
        let prefix = prefix.to_lowercase();
        let all = self.menu_commands();
        let mut found: Vec<CommandInfo> = all
            .iter()
            .filter(|c| c.name.to_lowercase().starts_with(&prefix))
            .cloned()
            .collect();
        found.extend(
            all.iter()
                .filter(|c| {
                    !c.name.to_lowercase().starts_with(&prefix)
                        && c.name.to_lowercase().contains(&prefix)
                })
                .cloned(),
        );
        found.truncate(24);
        found
    }

    /// Updates skill directories and disabled skill names and rescans `/` commands.
    pub fn set_extra_skills(
        &mut self,
        skill_dirs: Vec<String>,
        disabled_skills: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        if self.template.skill_dirs == skill_dirs
            && self.template.disabled_skills == disabled_skills
        {
            return;
        }
        self.template.skill_dirs = skill_dirs;
        self.template.disabled_skills = disabled_skills;
        self.extra = agent::ExtraCommands::load(&self.template);
        cx.notify();
    }

    pub(crate) fn complete_command(
        &mut self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = format!("/{name} ");
        self.composer.update(cx, |c, cx| {
            c.set_value(text, window, cx);
            c.focus(window, cx);
        });
        // Typing goes after the command, not before it.
        window.dispatch_action(Box::new(MoveToEnd), cx);
        self.command_ix = 0;
        cx.notify();
    }

    /// Opens the slash command list.
    pub fn show_commands(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.composer.update(cx, |c, cx| {
            if c.value().is_empty() {
                c.set_value("/", window, cx);
            }
            c.focus(window, cx);
        });
        self.command_ix = 0;
        cx.notify();
    }
}

/// A message that starts with a slash command: its name and the rest (trimmed).
pub(super) fn slash_command(text: &str) -> Option<(&str, &str)> {
    let text = text.trim_start().strip_prefix('/')?;
    let end = text.find(char::is_whitespace).unwrap_or(text.len());
    let name = &text[..end];
    (!name.is_empty() && !name.contains('/')).then(|| (name, text[end..].trim()))
}
