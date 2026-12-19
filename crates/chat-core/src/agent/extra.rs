//! Slash commands the chat offers on top of an agent's own: commands configured for the
//! agent ([`CustomCommand`]) and skills in configured folders. The chat expands them
//! itself ([`ExtraCommands::expand`]), so they work with any agent, even a plain program.

use std::path::PathBuf;

use super::event::SlashCommand;
use super::skills::{self, Skill};
use super::{AgentOptions, slash_command};

/// A slash command configured for an agent.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CustomCommand {
    /// Without the slash.
    pub name: String,
    pub description: String,
    /// What's sent in place of `/name arguments`: `$ARGUMENTS` becomes the arguments
    /// (added at the end when it isn't there). Empty: the command goes as typed.
    pub prompt: String,
}

/// The configured commands and skills of an agent.
#[derive(Clone, Debug, Default)]
pub struct ExtraCommands {
    custom: Vec<CustomCommand>,
    skills: Vec<Skill>,
}

impl ExtraCommands {
    /// The agent's configured commands, and the skills in its folders now.
    pub fn load(options: &AgentOptions) -> Self {
        let home = crate::env::home();
        let mut dirs: Vec<PathBuf> = options
            .skill_dirs
            .iter()
            .map(|d| d.trim())
            .filter(|d| !d.is_empty())
            .filter_map(|d| match d.strip_prefix("~/") {
                Some(rest) => home.as_ref().map(|h| h.join(rest)),
                None if d == "~" => home.clone(),
                None => Some(options.cwd.join(d)),
            })
            .collect();
        if options.environment == crate::Environment::Local {
            // The first skill of each name wins. Search agent folders, then the
            // current project, then the host's shared registry.
            let project =
                (!options.cwd.as_os_str().is_empty()).then(|| options.cwd.join(".bellona/skills"));
            for dir in project.iter().chain(options.global_skill_dir.iter()) {
                if !dirs.contains(dir) {
                    dirs.push(dir.clone());
                }
            }
        }
        if let Some(home) = &home {
            let global_skills = home.join(".bellona/skills");
            if !dirs.contains(&global_skills) {
                dirs.push(global_skills);
            }
        }
        let disabled = &options.disabled_skills;
        let skills = skills::scan(&dirs)
            .into_iter()
            .filter(|s| {
                !disabled
                    .iter()
                    .any(|d| d.eq_ignore_ascii_case(&s.command.name))
            })
            .collect();
        Self {
            custom: options
                .commands
                .iter()
                .filter(|c| !c.name.is_empty())
                .cloned()
                .collect(),
            skills,
        }
    }

    /// The configured commands, for the menu.
    pub fn commands(&self) -> Vec<SlashCommand> {
        self.custom
            .iter()
            .map(|c| {
                let description = if !c.description.is_empty() {
                    c.description.clone()
                } else if c.prompt.is_empty() {
                    "Configured for this agent".to_string()
                } else {
                    c.prompt.replace("$ARGUMENTS", "…")
                };
                SlashCommand {
                    name: c.name.clone(),
                    description,
                    argument_hint: if c.prompt.contains("$ARGUMENTS") {
                        "<arguments>".into()
                    } else {
                        String::new()
                    },
                }
            })
            .collect()
    }

    /// Whether the configured command `name` has a prompt the chat sends for it.
    pub fn expands(&self, name: &str) -> bool {
        self.custom
            .iter()
            .any(|c| c.name == name && !c.prompt.is_empty())
    }

    /// The skills, for the menu.
    pub fn skills(&self) -> Vec<SlashCommand> {
        self.skills.iter().map(|s| s.command.clone()).collect()
    }

    /// What to send for `text` when it starts with one of these commands: a configured
    /// command's prompt, or a skill's instructions followed by the rest of the message.
    /// `None`: send it as typed (not one of these, a command without a prompt, or a
    /// skill the agent offers itself, as `agent_has` says).
    pub fn expand(&self, text: &str, agent_has: impl Fn(&str) -> bool) -> Option<String> {
        let (name, rest) = slash_command(text)?;
        if let Some(command) = self.custom.iter().find(|c| c.name == name) {
            if command.prompt.is_empty() {
                return None;
            }
            return Some(if command.prompt.contains("$ARGUMENTS") {
                command.prompt.replace("$ARGUMENTS", rest)
            } else if rest.is_empty() {
                command.prompt.clone()
            } else {
                format!("{}\n\n{rest}", command.prompt)
            });
        }
        let skill = self.skills.iter().find(|s| s.command.name == name)?;
        if agent_has(name) {
            return None;
        }
        let instructions = skills::instructions(&skill.dir)?;
        let mut out = format!("Follow the \"{name}\" skill:\n\n{instructions}");
        if !rest.is_empty() {
            out.push_str("\n\n---\n\n");
            out.push_str(rest);
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn global_skills_are_a_local_fallback_across_projects() {
        let root = std::env::temp_dir().join(format!("chat-global-{}", std::process::id()));
        let global = root.join("portable/skills");
        let mut options = AgentOptions::new(root.join("first"));
        options.global_skill_dir = Some(global.clone());
        assert!(ExtraCommands::load(&options).skills().is_empty());

        let install = |dir: PathBuf, body: &str| {
            let skill = dir.join("audit");
            fs::create_dir_all(&skill).unwrap();
            fs::write(skill.join("SKILL.md"), body).unwrap();
        };
        install(global.clone(), "Shared instructions");
        let shared = ExtraCommands::load(&options);
        assert_eq!(shared.skills().len(), 1);
        assert!(
            shared
                .expand("/audit", |_| false)
                .unwrap()
                .contains("Shared instructions")
        );
        assert_eq!(shared.expand("/audit", |_| true), None);

        install(options.cwd.join(".bellona/skills"), "Project instructions");
        let project = ExtraCommands::load(&options);
        assert_eq!(project.skills().len(), 1);
        assert!(
            project
                .expand("/audit", |_| false)
                .unwrap()
                .contains("Project instructions")
        );

        options.skill_dirs = vec!["custom".into()];
        install(options.cwd.join("custom"), "Agent instructions");
        let configured = ExtraCommands::load(&options);
        assert_eq!(configured.skills().len(), 1);
        assert!(
            configured
                .expand("/audit", |_| false)
                .unwrap()
                .contains("Agent instructions")
        );

        options.skill_dirs.clear();
        options.cwd = root.join("second");
        assert_eq!(
            ExtraCommands::load(&options).expand("/audit", |_| false),
            shared.expand("/audit", |_| false)
        );
        for environment in [
            crate::Environment::Ssh {
                host: "build".into(),
            },
            crate::Environment::Cloud,
        ] {
            options.environment = environment;
            assert!(ExtraCommands::load(&options).skills().is_empty());
        }

        options.environment = crate::Environment::Local;
        fs::remove_dir_all(root).unwrap();
        assert!(ExtraCommands::load(&options).skills().is_empty());
    }

    #[test]
    fn discovers_project_skills_in_local_chat() {
        let root = std::env::temp_dir().join(format!("chat-registry-{}", std::process::id()));
        let project = root.join(".bellona/skills/roadmap");
        let custom = root.join("custom/roadmap");
        fs::create_dir_all(&project).unwrap();
        fs::create_dir_all(&custom).unwrap();
        fs::write(project.join("SKILL.md"), "Project instructions").unwrap();
        fs::write(custom.join("SKILL.md"), "Agent instructions").unwrap();

        let mut options = AgentOptions::new(&root);
        let local = ExtraCommands::load(&options);
        assert_eq!(local.skills().len(), 1);
        assert!(
            local
                .expand("/roadmap", |_| false)
                .unwrap()
                .contains("Project instructions")
        );
        assert_eq!(local.expand("/roadmap", |_| true), None);

        options.skill_dirs = vec!["custom".into()];
        let configured = ExtraCommands::load(&options);
        assert_eq!(configured.skills().len(), 1);
        assert!(
            configured
                .expand("/roadmap", |_| false)
                .unwrap()
                .contains("Agent instructions")
        );

        options.skill_dirs.clear();
        for environment in [
            crate::Environment::Ssh {
                host: "build".into(),
            },
            crate::Environment::Cloud,
        ] {
            options.environment = environment;
            assert!(ExtraCommands::load(&options).skills().is_empty());
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn relative_and_absolute_project_roots_offer_the_same_skills() {
        let relative = PathBuf::from(format!("chat-relative-project-{}", std::process::id()));
        let skill = relative.join(".bellona/skills/review");
        fs::create_dir_all(&skill).unwrap();
        fs::write(skill.join("SKILL.md"), "Review the project").unwrap();
        let commands = |path| ExtraCommands::load(&AgentOptions::new(path)).skills();
        let absolute_skills = commands(relative.canonicalize().unwrap());
        let relative_skills = commands(relative.clone());
        fs::remove_dir_all(relative).unwrap();

        assert_eq!(absolute_skills.len(), 1);
        assert_eq!(relative_skills, absolute_skills);
    }

    #[test]
    fn expands_configured_commands_and_skills() {
        let root = std::env::temp_dir().join(format!("chat-extra-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("skills/tidy")).unwrap();
        fs::write(
            root.join("skills/tidy/SKILL.md"),
            "---\nname: tidy\ndescription: Tidy up.\n---\nRemove dead code.\n",
        )
        .unwrap();
        let mut options = AgentOptions::new(&root);
        options.commands = vec![
            CustomCommand {
                name: "fix".into(),
                description: String::new(),
                prompt: "Fix the failing test in $ARGUMENTS".into(),
            },
            CustomCommand {
                name: "lint".into(),
                description: "Lint".into(),
                prompt: "Run the linter".into(),
            },
            CustomCommand {
                name: "native".into(),
                ..CustomCommand::default()
            },
        ];
        options.skill_dirs = vec!["skills".into(), "missing".into()];
        let extra = ExtraCommands::load(&options);
        let no = |_: &str| false;

        assert_eq!(
            extra.expand("/fix src/a.rs", no).as_deref(),
            Some("Fix the failing test in src/a.rs")
        );
        assert_eq!(
            extra.expand("/lint fast", no).as_deref(),
            Some("Run the linter\n\nfast")
        );
        assert_eq!(extra.expand("/native x", no), None, "no prompt: as typed");
        assert_eq!(extra.expand("hello", no), None);
        assert_eq!(
            extra.expand("/tidy the parser", no).as_deref(),
            Some("Follow the \"tidy\" skill:\n\nRemove dead code.\n\n---\n\nthe parser")
        );
        assert_eq!(
            extra.expand("/tidy", |n| n == "tidy"),
            None,
            "the agent's own wins"
        );

        let commands = extra.commands();
        assert_eq!(commands[0].argument_hint, "<arguments>");
        assert_eq!(commands[0].description, "Fix the failing test in …");
        assert_eq!(extra.skills()[0].description, "Tidy up.");
        let _ = fs::remove_dir_all(&root);
    }
}
