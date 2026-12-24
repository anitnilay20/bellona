#[test]
fn a_folder_split_between_coordinators_is_not_given_a_new_one() {
    let c = |id: &str, scope: &str| Coordinator {
        id: id.into(),
        title: id.into(),
        project: "p".into(),
        scope: vec![scope.into()],
        ..Default::default()
    };
    let s = Snapshot {
        coordinators: vec![
            c("web", "apps/web/public/**"),
            c("web-2", "apps/web/src/**"),
            c("api", "crates/api/**"),
        ],
        ..Default::default()
    };
    assert_eq!(
        route(&s, "p", "Fix the flaky login test in apps/web", &[]),
        Route::Ask
    );
    let s = Snapshot {
        coordinators: vec![c("web-2", "apps/web/src/**"), c("api", "crates/api/**")],
        ..Default::default()
    };
    assert!(matches!(
        route(&s, "p", "Tidy apps/web", &[]),
        Route::To(to, _) if to.id == "web-2"
    ));
}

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

fn folders() -> Vec<String> {
    [
        "services",
        "services/payments",
        "services/payments/migrations",
        "services/search",
        "web",
        "web/src",
        "docs",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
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
fn a_task_goes_to_the_coordinator_it_names_then_the_one_owning_its_path() {
    let mut web = coordinator("web", &["web/**"]);
    web.guards.exclude = vec!["web/vendor/**".into()];
    let s = snapshot(vec![coordinator("api", &["api/**"]), web]);
    let f = folders();
    assert_eq!(
        route(&s, "shop", "api: add rate limits", &f),
        Route::To(&s.coordinators[0], Reason::Named)
    );
    assert_eq!(
        route(&s, "shop", "Fix the button in `web/src/app.tsx`", &f),
        Route::To(&s.coordinators[1], Reason::Path("web/src/app.tsx".into()))
    );
    // A folder it took out of its scope isn't its.
    assert!(matches!(
        route(&s, "shop", "bump web/vendor/lib.js", &f),
        Route::Create(_)
    ));
}

#[test]
fn an_unowned_path_gets_a_new_coordinator_and_nothing_at_all_asks() {
    let s = snapshot(vec![
        coordinator("api", &["api/**"]),
        coordinator("web", &["web/**"]),
    ]);
    let f = folders();
    let Route::Create(d) = route(&s, "shop", "Add refunds in services/payments/refund.rs", &f)
    else {
        panic!("expected a new coordinator");
    };
    assert_eq!(d.title, "payments");
    assert_eq!(d.scope, vec!["services/payments/**"]);
    assert_eq!(d.guards.created_by, Some(ActorKind::Orchestrator));
    assert!(d.validate(&s).is_ok());
    assert_eq!(route(&s, "shop", "Make it faster", &f), Route::Ask);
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
    let mut setup = coordinator("setup", &[".bellona/**"]);
    setup.guards.protected = vec!["**".into()];
    let s = snapshot(vec![setup]);
    // Not "the only coordinator": a project with just it gets one for all of it.
    assert!(matches!(
        route(&s, "shop", "Make it faster", &[]),
        Route::Create(_)
    ));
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
    let s = snapshot(vec![coordinator("web", &["web/**"]), sso]);
    // Its words send work to it; it owns no files.
    assert!(matches!(
        route(&s, "shop", "Fix the SAML login redirect", &[]),
        Route::To(c, Reason::Keyword(_)) if c.id == "sso"
    ));
    assert!(!owns(&s.coordinators[1], "web/login.ts"));
}

#[test]
fn a_word_that_is_a_folders_name_asks_instead_of_creating() {
    // "sso" is scripts/sso's name, but SSO work isn't that folder's: the user says.
    let s = snapshot(vec![
        coordinator("api", &["api/**"]),
        coordinator("web", &["web/**"]),
    ]);
    let f = folders();
    let task = "Add refunds to the payments service";
    assert_eq!(route(&s, "shop", task, &f), Route::Ask);
    // The Inbox offers it as a choice.
    assert_eq!(
        named_folder(task, &f).as_deref(),
        Some("services/payments/**")
    );
    assert_eq!(named_folder("Fix services/payments/x.rs", &f), None);
}

#[test]
fn keywords_and_the_folder_name_route_too() {
    let mut pay = coordinator("billing", &["services/payments/**"]);
    pay.guards.keywords = vec!["stripe".into()];
    let s = snapshot(vec![coordinator("api", &["api/**"]), pay]);
    let f = folders();
    assert_eq!(
        route(&s, "shop", "Upgrade the Stripe SDK", &f),
        Route::To(&s.coordinators[1], Reason::Keyword("stripe".into()))
    );
    assert_eq!(
        route(&s, "shop", "payments are slow", &f),
        Route::To(&s.coordinators[1], Reason::Keyword("payments".into()))
    );
}

#[test]
fn an_empty_project_gets_one_coordinator_for_all_of_it() {
    let s = snapshot(vec![]);
    let Route::Create(d) = route(&s, "shop", "Make it faster", &[]) else {
        panic!("expected a new coordinator");
    };
    assert_eq!(
        (d.title.as_str(), d.scope.clone()),
        ("shop", vec!["**".into()])
    );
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
    // A coordinator with root files among its globs isn't the project's catch-all.
    let mut s = Snapshot::default();
    for (id, scope) in [
        ("shared-core", vec!["packages/common/**", "*", ".*"]),
        ("billing", vec!["billing/**"]),
    ] {
        s.coordinators.push(Coordinator {
            id: id.into(),
            title: id.into(),
            project: "p".into(),
            scope: scope.into_iter().map(String::from).collect(),
            ..Default::default()
        });
    }
    assert_eq!(
        route(&s, "p", "Look into the flaky deploys", &[]),
        Route::Ask
    );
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
