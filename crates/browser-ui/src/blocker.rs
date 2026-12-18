//! App-wide ad and tracker blocking state (a GPUI global).
//!
//! `refresh` loads and converts filter lists on a background thread, compiles them in
//! WebKit, then bumps `generation`; windows observe the global and attach the new lists
//! to their tabs. Settings changes that affect blocking call [`sync_with_settings`].

use std::{rc::Rc, time::SystemTime};

use browser_core::adblock::{self, BlockerConfig};
use gpui_kit::*;

use crate::{
    engine::content_blocker::{self, CompiledList},
    state::AppState,
};

#[derive(Clone, Debug)]
pub enum BlockerStatus {
    Off,
    Preparing,
    Ready {
        rules: usize,
        lists: Vec<&'static str>,
        updated: Option<SystemTime>,
        /// WebKit rejected element hiding, so only requests are blocked.
        network_only: bool,
    },
    Failed(String),
}

pub struct Blocker {
    /// Bumped whenever `lists` changes.
    pub generation: u64,
    pub lists: Rc<Vec<CompiledList>>,
    pub status: BlockerStatus,
    /// Download or compile problems from the latest refresh.
    pub warnings: Vec<String>,
    config: Option<BlockerConfig>,
    /// Lets a newer refresh win over one still in flight.
    seq: u64,
}

impl Global for Blocker {}

impl Blocker {
    pub fn init(cx: &mut App) {
        cx.set_global(Self {
            generation: 0,
            lists: Rc::new(Vec::new()),
            status: BlockerStatus::Off,
            warnings: Vec::new(),
            config: None,
            seq: 0,
        });
        refresh(cx, false);
    }

    pub fn get(cx: &App) -> &Self {
        cx.global::<Self>()
    }

    pub fn is_busy(&self) -> bool {
        matches!(self.status, BlockerStatus::Preparing)
    }
}

/// Refreshes if the blocking settings changed since the last refresh.
pub fn sync_with_settings(cx: &mut App) {
    let config = AppState::settings(cx).blocker_config();
    if Blocker::get(cx).config.as_ref() != Some(&config) {
        refresh(cx, false);
    }
}

/// Rebuilds the rule lists. `force_download` fetches fresh filter lists even if the
/// cached ones are recent.
pub fn refresh(cx: &mut App, force_download: bool) {
    let config = AppState::settings(cx).blocker_config();
    let blocker = cx.global_mut::<Blocker>();
    blocker.seq += 1;
    let seq = blocker.seq;
    blocker.config = Some(config.clone());
    blocker.warnings.clear();
    if !config.enabled() {
        blocker.status = BlockerStatus::Off;
        blocker.lists = Rc::new(Vec::new());
        blocker.generation += 1;
        return;
    }
    blocker.status = BlockerStatus::Preparing;

    let prepare = cx.background_spawn(async move { adblock::prepare(&config, force_download) });
    cx.spawn(async move |cx| {
        let prepared = prepare.await;
        let mut lists = Vec::new();
        let mut warnings = prepared.errors;
        let mut network_only = false;
        let mut rules = 0;
        let mut identifiers = Vec::new();
        for set in &prepared.sets {
            match content_blocker::compile(set).await {
                Ok((list, fallback)) => {
                    lists.push(list);
                    network_only |= fallback;
                    rules += set.rules;
                    identifiers.push(set.identifier.clone());
                }
                Err(err) => warnings.push(format!(
                    "{}: WebKit couldn't compile the rules ({err})",
                    set.name
                )),
            }
        }
        cx.update(|cx| {
            let blocker = cx.global_mut::<Blocker>();
            if blocker.seq != seq {
                return;
            }
            blocker.status = if lists.is_empty() {
                BlockerStatus::Failed(
                    warnings
                        .first()
                        .cloned()
                        .unwrap_or_else(|| "no filter lists available".into()),
                )
            } else {
                BlockerStatus::Ready {
                    rules,
                    lists: prepared.lists,
                    updated: prepared.updated,
                    network_only,
                }
            };
            for warning in &warnings {
                eprintln!("content blocker: {warning}");
            }
            eprintln!("content blocker: {:?}", blocker.status);
            blocker.warnings = warnings;
            blocker.lists = Rc::new(lists);
            blocker.generation += 1;
            content_blocker::remove_stale(identifiers);
        });
    })
    .detach();
}

/// Whether blocking applies to `url` right now.
pub fn active_for(url: &str, cx: &App) -> bool {
    let settings = AppState::settings(cx);
    (settings.block_ads || settings.block_trackers)
        && (url.starts_with("http://") || url.starts_with("https://"))
        && !adblock::is_allowlisted(&settings.adblock_allowlist, url)
}

/// Turns blocking off (or back on) for the site of `url`. Returns whether it is now allowed.
pub fn toggle_site(url: &str, cx: &mut App) -> Option<bool> {
    let site = adblock::site_of(url)?;
    let mut allowed = false;
    AppState::update_settings(cx, |s| {
        let before = s.adblock_allowlist.len();
        s.adblock_allowlist
            .retain(|d| *d != site && !site.ends_with(&format!(".{d}")));
        if s.adblock_allowlist.len() == before {
            s.adblock_allowlist.push(site.clone());
            s.adblock_allowlist.sort();
            allowed = true;
        }
    });
    Some(allowed)
}
