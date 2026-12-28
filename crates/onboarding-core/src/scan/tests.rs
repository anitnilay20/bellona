use super::*;

fn touch(root: &Path, rel: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, "x").unwrap();
}

#[test]
fn breaks_a_folder_into_its_children() {
    let files: Vec<String> = [
        "apps/web/a.ts",
        "apps/web/b/c.ts",
        "apps/api/x.rs",
        "apps/README.md",
        "lib/z.ts",
    ]
    .map(String::from)
    .to_vec();
    assert_eq!(
        break_up("apps/**", &files).unwrap(),
        [
            ("apps/web/**".to_string(), 2),
            ("apps/*".to_string(), 1),
            ("apps/api/**".to_string(), 1)
        ]
    );
    assert!(
        break_up("apps/web/b/**", &files).is_none(),
        "one child: nothing to cut"
    );
    assert!(break_up("apps/*.ts", &files).is_none());
    assert_eq!(break_up("**", &files).unwrap().len(), 2);
    // Two globs: the globs themselves are the pieces.
    let pieces = split_pieces(&["apps/**".into(), "lib/**".into()], &files);
    assert_eq!(
        pieces,
        [("apps/**".to_string(), 4), ("lib/**".to_string(), 1)]
    );
    assert_eq!(split_pieces(&["apps/**".into()], &files).len(), 3);
}

#[test]
fn git_lists_what_it_does_not_ignore() {
    if real_git().is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let git = |args: &[&str]| {
        std::process::Command::new(real_git().unwrap())
            .arg("-C")
            .arg(root)
            .args(args)
            .output()
            .unwrap()
    };
    git(&["init", "-q"]);
    std::fs::write(root.join(".gitignore"), "gen/\n").unwrap();
    touch(root, "src/a.rs");
    touch(root, "gen/big.js");
    touch(root, ".bellona/worktrees/x/file");
    let mut listed = files(root);
    listed.sort();
    assert_eq!(listed, [".gitignore", "src/a.rs"]);
}

#[test]
fn globs() {
    assert!(glob_match("apps/web/**", "apps/web/src/main.ts"));
    assert!(glob_match("crates/*/src/**", "crates/api/src/lib.rs"));
    assert!(glob_match("**/*.pem", "a/b/key.pem"));
    assert!(glob_match(".env*", ".env.local"));
    assert!(!glob_match("apps/web/**", "apps/webby/x"));
    assert!(parse_globs("a/**, b/**").unwrap().len() == 2);
    assert!(parse_globs(" , ").is_err());
    assert!(parse_globs("/etc/**").is_err());
}

#[test]
fn cargo_and_pnpm_workspaces_become_domains() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nmembers = [\"crates/*\"]\n",
    )
    .unwrap();
    std::fs::write(
        root.join("pnpm-workspace.yaml"),
        "packages:\n  - 'apps/*'\n",
    )
    .unwrap();
    std::fs::write(root.join("package.json"), "{}").unwrap();
    touch(root, "crates/api/src/lib.rs");
    touch(root, "crates/api/Cargo.toml");
    touch(root, "crates/db/src/lib.rs");
    touch(root, "apps/web/src/main.ts");
    touch(root, "node_modules/x/index.js");
    let scan = manifest_scan(root);
    let names: Vec<&str> = scan.domains.iter().map(|d| d.name.as_str()).collect();
    assert_eq!(names, ["api", "db", "web"]);
    assert_eq!(scan.domains[0].file_count, 2);
    assert_eq!(scan.domains[0].globs, ["crates/api/**"]);
    assert!(!scan.grouped);
    let hints = stack_hints(root);
    assert!(hints.contains(&"Rust + TS".to_string()));
    assert!(hints.contains(&"Cargo workspace".to_string()));
}

#[test]
fn a_huge_monorepo_is_grouped_into_at_most_eight() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for i in 0..20 {
        touch(root, &format!("packages/core-{i}/index.ts"));
    }
    for i in 0..12 {
        touch(root, &format!("services/svc{i}/main.go"));
    }
    for i in 0..6 {
        touch(root, &format!("apps/app{i}/main.ts"));
    }
    let scan = manifest_scan(root);
    assert_eq!(scan.packages.len(), 38);
    assert!(scan.grouped);
    assert!(scan.domains.len() <= MAX_GROUPS);
    let total: usize = scan.domains.iter().map(|d| d.file_count).sum();
    assert_eq!(total, 38);
}

#[test]
fn a_plain_repo_gets_its_top_level_folders() {
    let dir = tempfile::tempdir().unwrap();
    touch(dir.path(), "src/main.py");
    touch(dir.path(), "tests/test_main.py");
    touch(dir.path(), "README.md");
    let scan = manifest_scan(dir.path());
    let names: Vec<&str> = scan.domains.iter().map(|d| d.name.as_str()).collect();
    assert_eq!(names, ["src", "tests"]);
}

#[test]
fn existing_config_states() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(existing(dir.path()), ExistingState::None);
    std::fs::create_dir_all(dir.path().join(".bellona")).unwrap();
    std::fs::write(
        dir.path().join(".bellona/project.json"),
        "{\n \"domains\": [}\n",
    )
    .unwrap();
    assert!(matches!(
        existing(dir.path()),
        ExistingState::BrokenJson { line: 2, .. }
    ));
    let bak = move_aside(dir.path()).unwrap();
    assert!(bak.ends_with("project.json.bak"));
    std::fs::write(
        dir.path().join(".bellona/project.json"),
        r#"{"domains":[{},{}],"initial_provider":"codex"}"#,
    )
    .unwrap();
    assert_eq!(
        existing(dir.path()),
        ExistingState::Onboarded {
            domains: 2,
            default_agent: Some("codex".into())
        }
    );
}

#[test]
fn ai_answers_are_parsed_from_noisy_output() {
    let files = vec![
        "crates/api/lib.rs".to_string(),
        "api/x.rs".into(),
        "apps/web/a.ts".into(),
    ];
    let out = "> reading Cargo.toml\n{\"note\": 1}\nHere you go:\n```json\n{\"domains\": [{\"name\": \"API\", \"globs\": [\"crates/api/**\", \"api/**\"]}, {\"name\": \"web\", \"glob\": \"apps/web/**\"}]}\n```\n";
    let ds = parse_ai_domains(out, &files).unwrap();
    assert_eq!(ds.len(), 2);
    assert_eq!(ds[0].name, "api");
    assert_eq!(ds[0].file_count, 2);
    assert_eq!(ds[1].globs, ["apps/web/**"]);
    assert_eq!(
        phase_of("> reading Cargo.toml, pnpm-workspace.yaml"),
        Some(0)
    );
    assert_eq!(phase_of("> grouping by ownership"), Some(2));
    let agents = vec![("codex".to_string(), "Codex CLI".to_string())];
    let with_rules = "{\"domains\":[{\"name\":\"web\",\"globs\":[\"apps/web/**\"]}],\"rules\":[{\"when\":\"UI work in web\",\"agent\":\"Codex CLI\",\"why\":\"TypeScript\"},{\"when\":\"x\",\"agent\":\"unknown\"}]}";
    let rules = parse_ai_suggestions(with_rules, &agents, "Codex CLI");
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0].agent, "codex");
}

#[cfg(unix)]
#[test]
fn the_ai_scan_streams_phases_and_falls_back_on_failure() {
    let dir = tempfile::tempdir().unwrap();
    touch(dir.path(), "crates/api/lib.rs");
    let mut ok = Command::new("/bin/sh");
    ok.args([
            "-c",
            "echo '> reading Cargo.toml'; echo '> grouping by ownership'; echo '{\"domains\":[{\"name\":\"api\",\"globs\":[\"crates/api/**\"]}]}'",
        ]);
    let mut events = Vec::new();
    let ds = ai_scan(
        ok,
        dir.path(),
        Duration::from_secs(5),
        &Cancel::new(),
        |e| events.push(e),
    )
    .unwrap();
    assert_eq!(ds[0].file_count, 1);
    assert!(events.contains(&ScanEvent::Phase(2)));
    assert!(events.iter().any(|e| matches!(e, ScanEvent::Stdout(_))));
    let mut bad = Command::new("/bin/sh");
    bad.args(["-c", "echo 'context limit' >&2; exit 1"]);
    let err = ai_scan(
        bad,
        dir.path(),
        Duration::from_secs(5),
        &Cancel::new(),
        |_| {},
    )
    .unwrap_err();
    assert!(
        err.contains("code 1") && err.contains("context limit"),
        "{err}"
    );
}
