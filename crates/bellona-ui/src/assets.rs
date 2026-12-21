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

/// Bellona's icon (the app icon, also its mark inside the app), as an image asset path.
pub const APP_ICON: &str = "images/bellona-icon.png";

/// The app icon's PNG bytes (for the Dock icon).
pub const APP_ICON_PNG: &[u8] = include_bytes!("../assets/bellona-icon.png");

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
            APP_ICON => Ok(Some(Cow::Borrowed(APP_ICON_PNG))),
            _ => AllAssets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut items = AllAssets.list(path)?;
        for extra in ["icons/chat.svg", "icons/terminal.svg", APP_ICON] {
            if extra.starts_with(path) {
                items.push(extra.into());
            }
        }
        Ok(items)
    }
}
