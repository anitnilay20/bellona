//! The languages the IDE knows, and the language servers behind them.
//!
//! Each [`Language`] maps file names to a syntax-highlighting grammar and, optionally, a
//! [`ServerSpec`]: how to start its language server, check that it works and install it.
//! The IDE doesn't bundle servers; it uses the ones on the user's `PATH` and offers the
//! install command when one is missing.

use std::path::Path;

/// A way to install a language server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Install {
    /// The shell command (run in the docked terminal, where the user sees it).
    pub command: &'static str,
    /// A program the command needs (`npm`, `go`, …), if any.
    pub needs: Option<&'static str>,
}

/// A language server the IDE can start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ServerSpec {
    /// The key in settings ("rust-analyzer").
    pub id: &'static str,
    /// The program to run, looked up on `PATH`.
    pub command: &'static str,
    pub args: &'static [&'static str],
    /// Arguments that print a version and exit (checks that the server really runs: a
    /// rustup proxy without its component, say, fails here). `None`: being there is
    /// enough.
    pub version_args: Option<&'static [&'static str]>,
    /// Install commands, best first. Only those whose `needs` is found are offered.
    pub install: &'static [Install],
    pub homepage: &'static str,
    /// Files that mark a project root for this server.
    pub root_markers: &'static [&'static str],
    /// Does nothing for a file outside a project (no root marker above it):
    /// rust-analyzer needs a `Cargo.toml`. The IDE says so instead of staying silent.
    pub needs_project: bool,
}

/// A language: file names, the editor's grammar, and its server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Language {
    /// The LSP `languageId` ("rust", "typescriptreact").
    pub id: &'static str,
    /// Shown in the status bar.
    pub name: &'static str,
    /// Extensions, lowercase, without the dot.
    pub extensions: &'static [&'static str],
    /// Exact file names ("Makefile").
    pub file_names: &'static [&'static str],
    /// The grammar name for GPUI Kit's editor (`"text"`: none).
    pub highlight: &'static str,
    /// The [`ServerSpec::id`] of its server.
    pub server: Option<&'static str>,
}

pub const RUST_ANALYZER: ServerSpec = ServerSpec {
    id: "rust-analyzer",
    command: "rust-analyzer",
    args: &[],
    version_args: Some(&["--version"]),
    install: &[
        Install {
            command: "rustup component add rust-analyzer",
            needs: Some("rustup"),
        },
        Install {
            command: "brew install rust-analyzer",
            needs: Some("brew"),
        },
    ],
    homepage: "https://rust-analyzer.github.io",
    root_markers: &["Cargo.toml", "rust-project.json"],
    needs_project: true,
};

pub const TYPESCRIPT: ServerSpec = ServerSpec {
    id: "typescript-language-server",
    command: "typescript-language-server",
    args: &["--stdio"],
    version_args: Some(&["--version"]),
    install: &[Install {
        command: "npm install -g typescript-language-server typescript",
        needs: Some("npm"),
    }],
    homepage: "https://github.com/typescript-language-server/typescript-language-server",
    root_markers: &["tsconfig.json", "jsconfig.json", "package.json"],
    needs_project: false,
};

pub const PYRIGHT: ServerSpec = ServerSpec {
    id: "pyright",
    command: "pyright-langserver",
    args: &["--stdio"],
    version_args: None,
    install: &[
        Install {
            command: "npm install -g pyright",
            needs: Some("npm"),
        },
        Install {
            command: "pipx install pyright",
            needs: Some("pipx"),
        },
    ],
    homepage: "https://github.com/microsoft/pyright",
    root_markers: &[
        "pyproject.toml",
        "pyrightconfig.json",
        "setup.py",
        "setup.cfg",
        "requirements.txt",
    ],
    needs_project: false,
};

pub const GOPLS: ServerSpec = ServerSpec {
    id: "gopls",
    command: "gopls",
    args: &[],
    version_args: Some(&["version"]),
    install: &[Install {
        command: "go install golang.org/x/tools/gopls@latest",
        needs: Some("go"),
    }],
    homepage: "https://pkg.go.dev/golang.org/x/tools/gopls",
    root_markers: &["go.work", "go.mod"],
    needs_project: false,
};

pub const CLANGD: ServerSpec = ServerSpec {
    id: "clangd",
    command: "clangd",
    args: &[],
    version_args: Some(&["--version"]),
    install: &[
        #[cfg(target_os = "macos")]
        Install {
            command: "xcode-select --install",
            needs: None,
        },
        Install {
            command: "brew install llvm",
            needs: Some("brew"),
        },
    ],
    homepage: "https://clangd.llvm.org",
    root_markers: &[
        "compile_commands.json",
        "compile_flags.txt",
        ".clangd",
        "CMakeLists.txt",
    ],
    needs_project: false,
};

/// Every server the IDE knows, in the order the settings show them.
pub const SERVERS: &[ServerSpec] = &[RUST_ANALYZER, TYPESCRIPT, PYRIGHT, GOPLS, CLANGD];

const fn lang(
    id: &'static str,
    name: &'static str,
    extensions: &'static [&'static str],
    highlight: &'static str,
    server: Option<&'static str>,
) -> Language {
    Language {
        id,
        name,
        extensions,
        file_names: &[],
        highlight,
        server,
    }
}

/// Every language the IDE knows.
pub const LANGUAGES: &[Language] = &[
    lang("rust", "Rust", &["rs"], "rust", Some("rust-analyzer")),
    lang(
        "typescript",
        "TypeScript",
        &["ts", "mts", "cts"],
        "typescript",
        Some("typescript-language-server"),
    ),
    lang(
        "typescriptreact",
        "TSX",
        &["tsx"],
        "tsx",
        Some("typescript-language-server"),
    ),
    lang(
        "javascript",
        "JavaScript",
        &["js", "mjs", "cjs"],
        "javascript",
        Some("typescript-language-server"),
    ),
    lang(
        "javascriptreact",
        "JSX",
        &["jsx"],
        "tsx",
        Some("typescript-language-server"),
    ),
    lang(
        "python",
        "Python",
        &["py", "pyi"],
        "python",
        Some("pyright"),
    ),
    lang("go", "Go", &["go"], "go", Some("gopls")),
    lang("c", "C", &["c", "h"], "c", Some("clangd")),
    lang(
        "cpp",
        "C++",
        &["cc", "cpp", "cxx", "c++", "hh", "hpp", "hxx", "ipp"],
        "cpp",
        Some("clangd"),
    ),
    lang("json", "JSON", &["json", "jsonc"], "json", None),
    Language {
        file_names: &["Cargo.lock"],
        ..lang("toml", "TOML", &["toml"], "toml", None)
    },
    lang("yaml", "YAML", &["yml", "yaml"], "yaml", None),
    lang(
        "markdown",
        "Markdown",
        &["md", "markdown", "mdx"],
        "markdown",
        None,
    ),
    lang("html", "HTML", &["html", "htm"], "html", None),
    lang("css", "CSS", &["css", "scss"], "css", None),
    Language {
        file_names: &[".bashrc", ".zshrc", ".zshenv", ".profile", ".bash_profile"],
        ..lang("shellscript", "Shell", &["sh", "bash", "zsh"], "bash", None)
    },
];

/// Plain text: files no language claims.
pub const PLAIN_TEXT: Language = lang("plaintext", "Plain Text", &[], "text", None);

/// The language of a file, from its name.
pub fn for_path(path: &Path) -> &'static Language {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if let Some(language) = LANGUAGES.iter().find(|l| l.file_names.contains(&name)) {
        return language;
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    LANGUAGES
        .iter()
        .find(|l| l.extensions.contains(&ext.as_str()))
        .unwrap_or(&PLAIN_TEXT)
}

/// A server by its [`ServerSpec::id`].
pub fn server(id: &str) -> Option<&'static ServerSpec> {
    SERVERS.iter().find(|s| s.id == id)
}

/// The languages a server handles ("Rust", "TypeScript, TSX, JavaScript, JSX").
pub fn languages_of(server_id: &str) -> Vec<&'static Language> {
    LANGUAGES
        .iter()
        .filter(|l| l.server == Some(server_id))
        .collect()
}

/// Where a server should run for `file`: the workspace root when it holds one of the
/// server's root markers (one server for the whole project, as in a Cargo workspace),
/// else the nearest folder above the file that does, else the workspace root.
pub fn server_root(spec: &ServerSpec, workspace: &Path, file: &Path) -> std::path::PathBuf {
    let has_marker = |dir: &Path| spec.root_markers.iter().any(|m| dir.join(m).exists());
    if has_marker(workspace) {
        return workspace.to_path_buf();
    }
    let mut dir = file.parent();
    while let Some(d) = dir {
        if !d.starts_with(workspace) {
            break;
        }
        if has_marker(d) {
            return d.to_path_buf();
        }
        dir = d.parent();
    }
    workspace.to_path_buf()
}

/// Whether `root` (from [`server_root`]) holds one of the server's root markers.
pub fn has_project(spec: &ServerSpec, root: &Path) -> bool {
    spec.root_markers.iter().any(|m| root.join(m).exists())
}

/// The servers that a file with this name marks a project root for ("Cargo.toml").
pub fn servers_marked_by(file_name: &str) -> impl Iterator<Item = &'static ServerSpec> + '_ {
    SERVERS
        .iter()
        .filter(move |s| s.root_markers.contains(&file_name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_languages_by_name() {
        assert_eq!(for_path(Path::new("src/main.rs")).id, "rust");
        assert_eq!(for_path(Path::new("App.TSX")).id, "typescriptreact");
        assert_eq!(for_path(Path::new("x/Cargo.lock")).id, "toml");
        assert_eq!(for_path(Path::new(".zshrc")).id, "shellscript");
        assert_eq!(for_path(Path::new("LICENSE")).id, "plaintext");
        assert_eq!(for_path(Path::new("a.h")).server, Some("clangd"));
    }

    #[test]
    fn every_language_server_exists() {
        for language in LANGUAGES {
            if let Some(id) = language.server {
                assert!(server(id).is_some(), "{id}");
            }
        }
        for spec in SERVERS {
            assert!(!languages_of(spec.id).is_empty(), "{}", spec.id);
        }
    }

    #[test]
    fn picks_server_roots() {
        let dir = std::env::temp_dir().join(format!("gpui-ide-roots-{}", std::process::id()));
        let app = dir.join("web/app");
        std::fs::create_dir_all(app.join("src")).unwrap();
        std::fs::write(app.join("package.json"), "{}").unwrap();
        let file = app.join("src/index.ts");
        assert_eq!(server_root(&TYPESCRIPT, &dir, &file), app);
        // No marker: the workspace.
        assert_eq!(server_root(&GOPLS, &dir, &file), dir);
        // A marker at the top wins over nearer ones.
        std::fs::write(dir.join("package.json"), "{}").unwrap();
        assert_eq!(server_root(&TYPESCRIPT, &dir, &file), dir);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
