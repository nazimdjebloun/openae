//! The app's assets: openAE's own files under `assets/`, then gpui-kit's complete
//! icon catalog (the component default set plus the rest of Lucide), so any
//! `IconName` a view reaches for draws its mark.

use std::borrow::Cow;

use gpui_kit::{AssetSource, SharedString};

#[derive(rust_embed::RustEmbed)]
#[folder = "assets"]
struct Own;

/// openAE's asset source; pass it to `with_assets`.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui_kit::Result<Option<Cow<'static, [u8]>>> {
        match Own::get(path) {
            Some(file) => Ok(Some(file.data)),
            None => gpui_kit::assets::AllAssets.load(path),
        }
    }

    fn list(&self, path: &str) -> gpui_kit::Result<Vec<SharedString>> {
        let mut paths: Vec<SharedString> = Own::iter()
            .filter(|asset| asset.starts_with(path))
            .map(|asset| asset.into_owned().into())
            .collect();
        paths.extend(gpui_kit::assets::AllAssets.list(path)?);
        Ok(paths)
    }
}
