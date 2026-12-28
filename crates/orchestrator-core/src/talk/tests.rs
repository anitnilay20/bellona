#[test]
fn internal_captain_instructions_shorten_to_muted_notes() {
    assert_eq!(
        internal_note(
            "The user moved the quest \"Fix login\" (q-1) from To do to Doing on the board. \
             Treat it as an instruction: move the quest there."
        ),
        Some("Moved \"Fix login\" from To do to Doing".to_string())
    );
    assert_eq!(
        internal_note("(Roll-up) Mates posted about tasks they share."),
        Some("Rolled up shared task updates".to_string())
    );
    assert_eq!(
        internal_note("(Answer from the Inbox) You asked: \"Ship?\". The user answered: Yes."),
        Some("Answered from the Inbox".to_string())
    );
    assert_eq!(
        internal_note("(Still open from before Bellona restarted.) Bot stopped."),
        Some("Resumed after restart".to_string())
    );
    assert_eq!(internal_note("Add dark mode to settings"), None);
}

#[test]
fn a_stuck_worker_asks_the_user() {
    let said = "The devbox is reachable and saved. Codex on the new machine needs your \
                    personal sign-in before it can run a remote worker. Please run `ssh -t \
                    sso-dev 'codex login --device-auth'` in your terminal and follow the prompt.";
    let (q, options) = needs_you(said, None).unwrap();
    assert!(
        q.starts_with("It needs you: Codex on the new machine needs your"),
        "{q}"
    );
    assert_eq!(options[0], "Done, carry on");
    let (q, options) = needs_you(
        "All set up.",
        Some("Remote Codex login status still reports Not logged in."),
    )
    .unwrap();
    assert!(q.contains("Its checks failed: Remote Codex login"), "{q}");
    assert_eq!(options[0], "I fixed it, check again");
    assert_eq!(needs_you("Fixed the form. Tests pass.", None), None);
}

use super::*;

fn snapshot() -> Snapshot {
    let mut s = Snapshot::default();
    let mut q = Quest {
        id: "q1".into(),
        title: "VULN-498 token leak".into(),
        source: String::new(),
        source_kind: SourceKind::Text,
        projects: vec!["p".into()],
        coordinators: vec!["shared-core".into()],
        stage: Stage::Building,
        side: None,
        paused: false,
        prs: Vec::new(),
        events: Vec::new(),
        spend_usd: 0.0,
        estimate_usd: None,
    };
    s.quests.push(q.clone());
    q.id = "q2".into();
    q.title = "Dark mode toggle".into();
    s.quests.push(q);
    s.coordinators.push(Coordinator {
        id: "shared-core".into(),
        project: "p".into(),
        workers: vec![Worker {
            slug: "worker-865c0271".into(),
            agent: "codex".into(),
            model: None,
            status: WorkerStatus::Completed,
            ctx_pct: 0,
            worktree: None,
            disk_bytes: 0,
            quest: Some("q1".into()),
            last_activity_at: None,
            spend_usd: 0.0,
            progress: Some("Found VULN-498 already fixed in #1123".into()),
            checks: None,
        }],
        ..Coordinator::default()
    });
    s
}

#[test]
fn a_status_question_is_answered_from_the_quest() {
    let s = snapshot();
    let (reply, quest) = status_reply(&s, Some("p"), "what happened with vuln-498?");
    assert_eq!(quest.as_deref(), Some("q1"));
    assert!(reply.contains("worker-865c0271 on shared-core (codex) finished"));
    assert!(reply.contains("already fixed"));
    let (reply, quest) = status_reply(&s, Some("p"), "what's going on?");
    assert!(quest.is_none());
    assert!(reply.contains("0 workers running"));
}

#[test]
fn a_closing_question_and_its_choices_are_found() {
    let text = "I checked the ticket history.\n\nSecurity reopened VULN-506 for a retest. \
                    Should I close it on the existing evidence or leave it open?\n\n\
                    - Keep In Review until the paid-plan retest\n\
                    - Mark **Done** based on the verified fix\n";
    let (q, options) = closing_question(text).unwrap();
    assert!(q.starts_with("Security reopened VULN-506"));
    assert!(q.ends_with("leave it open?"));
    assert_eq!(
        options,
        vec![
            "Keep In Review until the paid-plan retest".to_string(),
            "Mark Done based on the verified fix".to_string()
        ]
    );
    assert_eq!(
        closing_question("Do you want me to push it?"),
        Some(("Do you want me to push it?".to_string(), Vec::new()))
    );
    // A report that doesn't end by asking.
    assert_eq!(
        closing_question("Why did it fail? A typo. Fixed and tested."),
        None
    );
    assert_eq!(closing_question("Done:\n- fixed a\n- fixed b"), None);
}

#[test]
fn a_coordinator_answers_about_its_own_work() {
    let s = snapshot();
    let c = s.coordinator("shared-core").unwrap();
    let (reply, quest) = coordinator_reply(&s, c, "did you finish vuln-498?");
    assert_eq!(quest.as_deref(), Some("q1"));
    assert!(reply.contains("already fixed"));
    // Asked about nothing of its: how it stands.
    let (reply, quest) = coordinator_reply(&s, c, "how are things?");
    assert!(quest.is_none());
    assert!(reply.starts_with("I'm shared-core"));
}

#[test]
fn a_finished_worker_without_changes_has_nothing_to_merge() {
    let s = snapshot();
    let (c, w) = s.workers().next().unwrap();
    let line = finished_line(c, w, s.quest("q1"), false);
    assert!(line.contains("nothing to merge"));
    assert!(line.contains("already fixed"));
}

#[test]
fn a_discovery_report_is_offered_to_hand_out() {
    let report = "Checked 4 issues; VULN-506 is already fixed.\n\n**Tasks:**\n- Fix the \
                      redirect in web/login (VULN-512)\n- Add a test for billing export\n";
    assert_eq!(
        discovered_tasks(report),
        [
            "Fix the redirect in web/login (VULN-512)",
            "Add a test for billing export"
        ]
    );
    assert!(discovered_tasks("Tasks:\n- none").is_empty());
    assert!(discovered_tasks("No list here.").is_empty());
    let line = discovery_line(
        "triage-open-bugs",
        &[ProposedTask {
            text: "Fix the redirect".into(),
            coordinator: Some("web".into()),
            reason: Some("it owns web/".into()),
        }],
    );
    assert!(line.contains("one thing"), "{line}");
    assert!(line.contains("\n• Fix the redirect → web"), "{line}");
    // Found now: no Mate is guessed; the orchestrator decides when it starts.
    let line = discovery_line(
        "triage-open-bugs",
        &[ProposedTask {
            text: "Add a test for billing export".into(),
            coordinator: None,
            reason: None,
        }],
    );
    assert!(
        line.ends_with("\n• Add a test for billing export"),
        "{line}"
    );
    assert!(
        line.contains("hand each to the right coordinator"),
        "{line}"
    );
}

#[test]
fn an_unrelated_question_doesnt_bring_up_a_task() {
    let s = snapshot();
    let q = "what all envs do you have access to? if i ask you to take a task on ssh will you be able to?";
    assert!(find_quests(&s, None, q).is_empty());
    let (said, quest) = first_reply(&s, None, q);
    assert_eq!(quest, None);
    assert!(said.starts_with("Let me think"), "{said}");
    assert!(is_status("what's going on?"));
}

#[test]
fn a_sign_in_is_offered_and_said_as_it_goes() {
    let (q, options) = sign_in_offer("web-fix-login", "codex", "sso-dev");
    assert!(q.contains("`codex` isn't signed in on sso-dev"));
    assert_eq!(options[0], "Sign in on sso-dev");
    assert_eq!(&options[1..], [FAILED_HERE, FAILED_CANCEL]);

    let (q, options) = sign_in_status(
        "codex",
        "sso-dev",
        true,
        Some("WXYZ-12AB"),
        false,
        false,
        None,
    );
    assert!(q.contains("enter the code `WXYZ-12AB`"));
    assert_eq!(
        options,
        ["Copy code WXYZ-12AB", SIGN_IN_REOPEN, SIGN_IN_STOP]
    );
    assert_eq!(copied(&options[0]), Some("WXYZ-12AB"));
    assert_eq!(copied(SIGN_IN_REOPEN), None);
    assert_eq!(copied("Copy code "), None);
    let (q, _) = sign_in_status("claude", "sso-dev", true, None, true, false, None);
    assert!(q.contains("paste it here and press Send"));
    let (q, options) = sign_in_status(
        "codex",
        "sso-dev",
        true,
        None,
        false,
        false,
        Some(Err("Login cancelled.")),
    );
    assert!(q.ends_with("didn't work: Login cancelled. Try again, or run it on this computer."));
    assert_eq!(options[0], SIGN_IN_AGAIN);
}

#[test]
fn a_sign_in_error_on_another_computer_says_where_to_sign_in() {
    let error = "Codex stopped (exit code 1).\n\nwarning: Untrusted project-local \
                     configuration is disabled.\nError: Not logged in. Run `codex login` or \
                     set CODEX_API_KEY.";
    let (q, options) = failure_question("worker-6eb5", error, "codex", Some("sso-dev"));
    assert!(q.contains("`codex` isn't signed in on sso-dev"), "{q}");
    assert!(q.contains("run `codex login` on sso-dev"), "{q}");
    assert_eq!(options, [FAILED_RETRY, FAILED_HERE, FAILED_CANCEL]);
    // Here: no "this computer" choice, and the agent's own command.
    let (q, options) = failure_question("w", "Invalid API key · Please run /login", "claude", None);
    assert!(q.contains("Run `claude` in a terminal"), "{q}");
    assert_eq!(options, [FAILED_RETRY, FAILED_CANCEL]);
}

#[test]
fn any_other_error_is_said_in_its_own_words() {
    let (q, _) = failure_question(
        "w",
        "warning: slow disk\nError: cargo wasn't found",
        "codex",
        None,
    );
    assert_eq!(
        q,
        "w stopped: Error: cargo wasn't found. Fix it and try again, or tell it what to do."
    );
    assert!(!means_signed_out("cargo wasn't found"));
    let (q, _) = failure_question(
        "w",
        "devbox has no clone of this project. Clone it there first.",
        "claude",
        Some("devbox"),
    );
    assert_eq!(
        q,
        "w stopped on devbox: devbox has no clone of this project. Clone it there first."
    );
}
