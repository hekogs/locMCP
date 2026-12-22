use gpui::{AssetSource, SharedString};
use std::borrow::Cow;

pub const HOME: &str = "icons/house.svg";
pub const SETTINGS: &str = "icons/settings.svg";
pub const REFRESH: &str = "icons/refresh-cw.svg";
const ICONS: [(&str, &str); 3] = [
    (HOME, include_str!("../../Image/house.svg")),
    (SETTINGS, include_str!("../../Image/settings.svg")),
    (REFRESH, include_str!("../../Image/refresh-cw.svg")),
];

pub struct Assets;
impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        if path == "status/connecting.svg" {
            return Ok(Some(Cow::Borrowed(
                crate::connection_indicator::ARC_SVG.as_bytes(),
            )));
        }
        Ok(ICONS
            .iter()
            .find(|(name, _)| *name == path)
            .map(|(_, svg)| {
                Cow::Owned(
                    svg.replace("stroke-width=\"2\"", "stroke-width=\"1.5\"")
                        .into_bytes(),
                )
            }))
    }
    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(ICONS
            .iter()
            .filter(|(name, _)| name.starts_with(path))
            .map(|(name, _)| SharedString::from(*name))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_navigation_assets_embedded() {
        let assets = Assets;
        assert_eq!(assets.list("icons/").unwrap().len(), 3);
        for (path, _) in ICONS {
            let data = assets.load(path).unwrap().unwrap();
            let svg = std::str::from_utf8(&data).unwrap();
            assert!(svg.starts_with("<svg"));
            assert!(svg.contains("viewBox=\"0 0 24 24\""));
            assert!(svg.contains("stroke-width=\"1.5\""));
            assert!(svg.contains("stroke=\"currentColor\""));
        }
        assert!(assets.load("unknown").unwrap().is_none());
    }
}
