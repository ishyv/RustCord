//! hyv-share (built-in Rencord feature for this dedicated RustCord build):
//! send oversized files directly between paired friends in 1-on-1 DMs using
//! croc for file payloads and iroh for authenticated control messages.

use crate::{Category, Plugin, PluginMeta, SettingDef};

pub const ID: &str = "CrocShare";

pub struct CrocShare;

impl Plugin for CrocShare {
    fn settings(&self) -> Vec<SettingDef> {
        vec![SettingDef::text(
            "managed_folder",
            "Download folder",
            "Where verified hyv-share files are saved (leave blank for the default managed folder). Cleanup stays with you; nothing is deleted automatically.",
            "",
            false,
        )]
    }

    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: ID,
            name: "hyv-share",
            description: "Send oversized files in 1-on-1 DMs directly between paired friends via croc, with no Nitro cap. Ordinary attachments and text stay on Discord.",
            authors: &["hyv-share"],
            vencord_equivalent: None,
            default_enabled: true,
            category: Category::Media,
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn enabled_by_default_and_registered_once() {
        let plugins = crate::Rencord::load(None);
        let matches = plugins.entries().iter().filter(|p| p.meta.id == super::ID).count();
        assert_eq!(matches, 1);
        assert!(plugins.enabled(super::ID).is_some());
    }
}
