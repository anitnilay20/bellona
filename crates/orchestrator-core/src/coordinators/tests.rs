#[test]
fn a_ticket_link_suggests_the_coordinators_it_is_about() {
    let c = |id: &str, scope: &str| Coordinator {
        id: id.into(),
        title: id.into(),
        project: "p".into(),
        scope: vec![scope.into()],
        ..Default::default()
    };
    let s = Snapshot {
        coordinators: vec![
            c("billing", "services/billing/**"),
            c("api-keys", "services/api-keys/**"),
            c("auth-session", "apps/auth/**"),
            c("web", "apps/web/**"),
        ],
        ..Default::default()
    };
    let task = "https://linear.app/acme/issue/SEC-1/validate-api-key-lifecycle-after-logout \
                    need you help with this, what is the issue here";
    let ids: Vec<&str> = suggest(&s, "p", task, 5)
        .iter()
        .map(|c| c.id.as_str())
        .collect();
    assert_eq!(ids, vec!["api-keys"]);
    // Filler words alone suggest nothing.
    assert!(suggest(&s, "p", "need you help with this issue", 5).is_empty());
    // Another project's coordinators aren't offered.
    assert!(suggest(&s, "q", task, 5).is_empty());
}

use super::*;

fn coordinator(id: &str, scope: &[&str]) -> Coordinator {
    Coordinator {
        id: id.into(),
        title: id.into(),
        project: "shop".into(),
        scope: scope.iter().map(|s| s.to_string()).collect(),
        ..Default::default()
    }
}

fn snapshot(coordinators: Vec<Coordinator>) -> Snapshot {
    Snapshot {
        coordinators,
        accounts: vec![AgentAccount {
            id: "codex-work".into(),
            agent: "codex".into(),
            label: "work".into(),
            window_pct: 0,
            window_hours: 5,
            resets_at: 0,
        }],
        ..Default::default()
    }
}

#[test]
fn slugs_and_glob_roots() {
    assert_eq!(slug("  Payments API! "), "payments-api");
    assert_eq!(glob_root("services/payments/**"), "services/payments");
    assert_eq!(glob_root("src/**/*.rs"), "src");
    assert_eq!(glob_root("**"), "");
    assert_eq!(glob_root("web/"), "web");
}

#[test]
fn the_setup_coordinator_is_valid_and_never_takes_ordinary_work() {
    let s = snapshot(vec![coordinator("web", &["web/**"])]);
    let d = setup_draft(&s, "shop");
    assert!(d.validate(&s).is_ok(), "{:?}", d.validate(&s));
    assert_eq!((d.id().as_str(), d.title.as_str()), ("setup", "Bellona"));
    let mut setup = coordinator("setup", &[".bellona/**"]);
    setup.project = "other".into();
    let taken = snapshot(vec![setup]);
    let d = setup_draft(&taken, "shop");
    assert_eq!(d.id(), "setup-shop");
    assert!(is_setup_id(&d.id()));
}

#[test]
fn a_coordinator_can_run_its_workers_on_a_machine_that_is_set_up() {
    let mut s = snapshot(vec![coordinator("web", &["web/**"])]);
    s.environments = vec![
        RunEnvironment {
            id: "e1".into(),
            name: "sso-dev".into(),
            kind: RunEnvironmentKind::Ssh,
        },
        RunEnvironment {
            id: "e2".into(),
            name: "cloud".into(),
            kind: RunEnvironmentKind::Cloud,
        },
    ];
    let mut d = CoordinatorDraft {
        project: "shop".into(),
        title: "sso".into(),
        ..Default::default()
    };
    d.guards.keywords = vec!["sso".into()];
    d.guards.environment = Some("SSO-Dev".into());
    assert!(d.validate(&s).is_ok(), "{:?}", d.validate(&s));
    d.guards.environment = Some("nope".into());
    let e = d.validate(&s).unwrap_err();
    assert!(
        e.contains("no environment called nope") && e.contains("sso-dev"),
        "{e}"
    );
    d.guards.environment = Some("cloud".into());
    assert!(d.validate(&s).unwrap_err().contains("cloud yet"));
}

#[test]
fn a_coordinator_can_own_a_topic_instead_of_folders() {
    let s = snapshot(vec![coordinator("web", &["web/**"])]);
    let mut d = CoordinatorDraft {
        project: "shop".into(),
        title: "sso".into(),
        ..Default::default()
    };
    assert!(d.validate(&s).is_err(), "neither folders nor words");
    d.guards.keywords = vec!["sso".into(), "saml".into()];
    assert!(d.validate(&s).is_ok());
    let mut sso = coordinator("sso", &[]);
    sso.guards.keywords = vec!["sso".into(), "saml".into()];
    assert!(is_topic(&sso));
    assert_eq!(area(&sso), "tasks about sso, saml");
    // It owns no files.
    assert!(!owns(&sso, "web/login.ts"));
}

#[test]
fn drafts_say_what_is_missing() {
    let s = snapshot(vec![coordinator("api", &["api/**"])]);
    let mut d = CoordinatorDraft {
        project: "shop".into(),
        title: "API".into(),
        scope: vec!["api/**".into()],
        ..Default::default()
    };
    assert!(d.validate(&s).unwrap_err().contains("already"));
    d.title = "Jobs".into();
    d.scope = vec!["/etc/**".into()];
    assert!(d.validate(&s).unwrap_err().contains("relative"));
    d.scope = vec!["../x/**".into()];
    assert!(d.validate(&s).unwrap_err().contains("outside"));
    d.scope.clear();
    assert!(d.validate(&s).unwrap_err().contains("folders"));
}

#[test]
fn top_level_globs_dont_own_the_whole_project() {
    assert!(covers("**", ""));
    assert!(covers("**/*", "apps/web"));
    assert!(!covers("*", ""));
    assert!(covers("*", "README.md"));
    assert!(!covers("*", "apps/web"));
    assert!(covers(".*", ".gitignore"));
    assert!(!covers(".*", "README.md"));
    assert!(covers("_tmp_*/**", "_tmp_x/a.rs"));
    assert!(!covers("_tmp_*/**", "apps/x"));
    assert!(covers("packages/billing-*/**", "packages/billing-core/src"));
}

#[test]
fn a_task_says_where_it_runs() {
    let env = |id: &str, kind| RunEnvironment {
        id: id.into(),
        name: id.into(),
        kind,
    };
    let mut s = Snapshot {
        environments: vec![
            env("local", RunEnvironmentKind::Local),
            env("mobile-app", RunEnvironmentKind::Ssh),
            env("anit-cloud-dev", RunEnvironmentKind::Ssh),
        ],
        ..Default::default()
    };
    assert_eq!(
        pick_environment(&s, "Fix the login form"),
        EnvironmentPick::Default
    );
    // Mentioned, not asked for.
    assert_eq!(
        pick_environment(&s, "Fix the mobile-app login screen"),
        EnvironmentPick::Default
    );
    assert!(matches!(
        pick_environment(&s, "Fix the login screen, use mobile-app for it"),
        EnvironmentPick::To(e) if e.id == "mobile-app"
    ));
    assert!(matches!(
        pick_environment(&s, "Run the e2e suite on anit-cloud-dev"),
        EnvironmentPick::To(e) if e.id == "anit-cloud-dev"
    ));
    assert!(matches!(
        pick_environment(&s, "do this big refactor over ssh"),
        EnvironmentPick::Ask(v) if v.len() == 2
    ));
    assert!(matches!(
        pick_environment(&s, "run it in the cloud"),
        EnvironmentPick::Missing(m) if m.contains("No cloud environment")
    ));
    s.environments.truncate(2);
    assert!(matches!(
        pick_environment(&s, "do this big refactor over ssh"),
        EnvironmentPick::To(e) if e.id == "mobile-app"
    ));
}
