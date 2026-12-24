//! Sign-in and copy choices the orchestrator offers.

use super::*;

/// A choice that copies `text` instead of answering: "Copy code HI7D-XZ02W". The Inbox
/// copies it when it's picked and the item stays open.
pub fn copy_choice(text: &str) -> String {
    format!("Copy code {text}")
}

/// What a choice made with [`copy_choice`] copies; `None` for any other choice.
pub fn copied(option: &str) -> Option<&str> {
    option
        .strip_prefix("Copy code ")
        .filter(|t| !t.is_empty() && !t.contains(char::is_whitespace))
}

/// The choice that signs the agent in on `machine`: "Sign in on sso-dev".
pub fn sign_in_choice(machine: &str) -> String {
    format!("Sign in on {machine}")
}

/// What to ask when `worker` couldn't run because `agent` isn't signed in on `machine`,
/// and Bellona can run the agent's own sign-in there: one click, approved in the browser.
pub fn sign_in_offer(worker: &str, agent: &str, machine: &str) -> (String, Vec<String>) {
    (
        format!(
            "{worker} can't run: `{agent}` isn't signed in on {machine}. Sign in there with one \
             click: the sign-in page opens in your browser and you approve it. The worker \
             starts again by itself once it's done. Or run it on this computer, where \
             you're signed in."
        ),
        vec![
            sign_in_choice(machine),
            FAILED_HERE.to_string(),
            FAILED_CANCEL.to_string(),
        ],
    )
}

/// Where a sign-in of `agent` on `machine` is, as the Inbox says it, and its choices.
/// `url`: its page opened; `code`: the code to enter there; `paste`: the agent waits for
/// the code the page shows; `pasted`: one was sent; `done`: how it ended.
pub fn sign_in_status(
    agent: &str,
    machine: &str,
    url: bool,
    code: Option<&str>,
    paste: bool,
    pasted: bool,
    done: Option<Result<(), &str>>,
) -> (String, Vec<String>) {
    let waiting = || vec![SIGN_IN_REOPEN.to_string(), SIGN_IN_STOP.to_string()];
    match (done, url, code) {
        (Some(Err(why)), _, _) => (
            format!(
                "Signing `{agent}` in on {machine} didn't work: {}. Try again, or run it on \
                 this computer.",
                why.trim_end_matches('.')
            ),
            vec![
                SIGN_IN_AGAIN.to_string(),
                FAILED_HERE.to_string(),
                FAILED_CANCEL.to_string(),
            ],
        ),
        (Some(Ok(())), _, _) => (
            format!("`{agent}` is signed in on {machine}. The worker is starting again."),
            Vec::new(),
        ),
        (None, _, _) if pasted => (
            format!("Checking the code with `{agent}` on {machine}…"),
            vec![SIGN_IN_STOP.to_string()],
        ),
        (None, true, Some(code)) => (
            format!(
                "Approve the sign-in in your browser: enter the code `{code}` on the page \
                 that opened. The worker starts again by itself once `{agent}` is signed in \
                 on {machine}."
            ),
            [vec![copy_choice(code)], waiting()].concat(),
        ),
        (None, true, None) if paste => (
            format!(
                "Sign in on the page that opened in your browser. It then shows a code: \
                 paste it here and press Send, and `{agent}` finishes signing in on {machine}."
            ),
            waiting(),
        ),
        (None, true, None) => (
            format!(
                "Approve the sign-in on the page that opened in your browser. The worker \
                 starts again by itself once `{agent}` is signed in on {machine}."
            ),
            waiting(),
        ),
        (None, false, _) => (
            format!("Starting `{agent}`'s sign-in on {machine}…"),
            vec![SIGN_IN_STOP.to_string()],
        ),
    }
}

/// Whether an agent's error means it isn't signed in, whichever agent it is.
pub fn means_signed_out(text: &str) -> bool {
    let t = text.to_lowercase();
    [
        "not logged in",
        "not signed in",
        "please run /login",
        "run /login",
        "invalid api key",
        "oauth token has expired",
        "authentication_error",
        "please log in",
        "please sign in",
        "login required",
    ]
    .iter()
    .any(|k| t.contains(k))
}

/// The sign-in command an agent's error names (`Run \`codex login\` or …`), if any.
pub(super) fn login_command(text: &str) -> Option<String> {
    let lower = text.to_lowercase();
    let at = lower.find("run `")? + "run `".len();
    let end = at + text[at..].find('`')?;
    Some(text[at..end].trim().to_string()).filter(|c| !c.is_empty())
}
