//! Native-menu accelerators, embedded from the UI's shared shortcut definition so that menus,
//! on-screen labels and key handling cannot disagree.

use serde::Deserialize;

const SHORTCUTS_JSON: &str = include_str!("../../ui/src/lib/shortcuts.json");

/// Accelerators in Tauri syntax, e.g. `CmdOrCtrl+Shift+S`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Shortcut {
    keys: String,
    /// Replaces `keys` on Windows.
    windows: Option<String>,
}

impl Shortcut {
    /// Accelerator for the platform this binary was built for.
    pub(crate) fn accelerator(&self) -> &str {
        match &self.windows {
            Some(windows) if cfg!(target_os = "windows") => windows,
            _ => &self.keys,
        }
    }
}

/// One field per menu action id, so an id missing on either side fails to parse.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Shortcuts {
    #[serde(rename = "app.preferences")]
    pub(crate) preferences: Shortcut,
    #[serde(rename = "file.new")]
    pub(crate) new: Shortcut,
    #[serde(rename = "file.open")]
    pub(crate) open: Shortcut,
    #[serde(rename = "file.save")]
    pub(crate) save: Shortcut,
    #[serde(rename = "file.save_as")]
    pub(crate) save_as: Shortcut,
    #[serde(rename = "file.export")]
    pub(crate) export: Shortcut,
    #[serde(rename = "edit.undo")]
    pub(crate) undo: Shortcut,
    #[serde(rename = "edit.redo")]
    pub(crate) redo: Shortcut,
    #[serde(rename = "world.simulate")]
    pub(crate) simulate: Shortcut,
}

impl Shortcuts {
    pub(crate) fn load() -> serde_json::Result<Self> {
        serde_json::from_str(SHORTCUTS_JSON)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_shortcuts_parse_and_follow_the_platform() {
        let shortcuts = Shortcuts::load().expect("shortcuts.json matches the menu actions");
        assert_eq!(shortcuts.save_as.accelerator(), "CmdOrCtrl+Shift+S");
        let redo = if cfg!(target_os = "windows") {
            "Ctrl+Y"
        } else {
            "CmdOrCtrl+Shift+Z"
        };
        assert_eq!(shortcuts.redo.accelerator(), redo);
    }
}
