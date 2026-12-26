use super::*;

#[test]
fn workers_always_learn_their_area() {
    // A coordinator with nothing to say: just the task.
    let bare = Coordinator {
        title: "misc".into(),
        ..Default::default()
    };
    assert_eq!(worker_prompt("Tidy up", &bare), "Tidy up");
    // A folder and no guards: the area still comes with the task.
    let mut c = Coordinator {
        title: "payments".into(),
        scope: vec!["services/payments/**".into()],
        ..Default::default()
    };
    assert_eq!(
        worker_prompt("Add refunds", &c),
        "Add refunds\n\nFrom the payments coordinator:\n- Your area: services/payments/**.\n"
    );
    assert_eq!(worker_globs(&c), vec!["services/payments/**"]);
    c.guards.protected = vec!["services/payments/migrations/**".into()];
    c.guards.exclude = vec!["services/payments/fixtures/**".into()];
    c.memory.brief = "Keep the API stable.".into();
    let prompt = worker_prompt("Add refunds", &c);
    assert!(prompt.starts_with("Add refunds\n\nFrom the payments coordinator:"));
    assert!(prompt.contains("Never change: services/payments/migrations/**."));
    assert!(prompt.ends_with("Keep the API stable.\n"));
    assert_eq!(
        worker_globs(&c),
        vec![
            "services/payments/**",
            "!services/payments/fixtures/**",
            "!services/payments/migrations/**",
        ]
    );
}
