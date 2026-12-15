use std::borrow::Cow;

use gpui_kit::assets::AllAssets;
use gpui_kit::component::IconNamed;
use gpui_kit::{AssetSource, Result, SharedString};

/// Custom Bellona SVG icons resolved through [`BellonaAssets`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BellonaIcon {
    Chat,
    Terminal,
}

impl IconNamed for BellonaIcon {
    fn path(self) -> SharedString {
        match self {
            BellonaIcon::Chat => "icons/chat.svg",
            BellonaIcon::Terminal => "icons/terminal.svg",
        }
        .into()
    }
}

/// Bundled Bellona custom SVG assets with fallback to `gpui_kit::assets::AllAssets`.
pub struct BellonaAssets;

impl AssetSource for BellonaAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match path {
            "icons/chat.svg" => Ok(Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/chat.svg"
            )))),
            "icons/terminal.svg" => Ok(Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/terminal.svg"
            )))),
            _ => AllAssets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut items = AllAssets.list(path)?;
        for extra in ["icons/chat.svg", "icons/terminal.svg"] {
            if extra.starts_with(path) {
                items.push(extra.into());
            }
        }
        Ok(items)
    }
}
