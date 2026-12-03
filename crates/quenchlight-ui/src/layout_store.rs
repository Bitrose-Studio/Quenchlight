//! Saving and loading the workbench layout.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use gpui_kit::component::dock::DockAreaState;

/// The layout schema version. Bump it when the default panels change in a way
/// an old saved layout cannot represent; older layouts are then discarded.
pub const LAYOUT_VERSION: usize = 1;

/// Reads and writes the workbench layout as JSON.
#[derive(Debug, Clone)]
pub struct LayoutStore {
    path: Option<PathBuf>,
}

impl LayoutStore {
    /// A store at `path`.
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self {
            path: Some(path.into()),
        }
    }

    /// The per-user location: `QUENCHLIGHT_CONFIG_DIR` if set, otherwise the
    /// platform config directory. With neither, layouts are not persisted.
    pub fn default_location() -> Self {
        let dir = std::env::var_os("QUENCHLIGHT_CONFIG_DIR")
            .map(PathBuf::from)
            .or_else(|| {
                directories::ProjectDirs::from("dev", "Bitrose Studio", "Quenchlight")
                    .map(|dirs| dirs.config_dir().to_path_buf())
            });
        Self {
            path: dir.map(|dir| dir.join("layout.json")),
        }
    }

    /// Where the layout is stored, if anywhere.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// The saved layout, or `None` if there is none, it cannot be read, or it
    /// was written for a different [`LAYOUT_VERSION`].
    pub fn load(&self) -> Option<DockAreaState> {
        let path = self.path.as_ref()?;
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return None,
            Err(err) => {
                tracing::warn!(path = %path.display(), %err, "cannot read saved layout");
                return None;
            }
        };
        match serde_json::from_str::<DockAreaState>(&text) {
            Ok(state) if state.version == Some(LAYOUT_VERSION) => Some(state),
            Ok(state) => {
                tracing::info!(found = ?state.version, expected = LAYOUT_VERSION, "ignoring saved layout from another version");
                None
            }
            Err(err) => {
                tracing::warn!(path = %path.display(), %err, "ignoring corrupt saved layout");
                None
            }
        }
    }

    /// Write the layout. Writes to a temporary file first and renames it, so a
    /// crash mid-write never leaves a truncated layout behind.
    pub fn save(&self, state: &DockAreaState) -> io::Result<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let json = serde_json::to_string_pretty(state).map_err(io::Error::other)?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, json)?;
        fs::rename(&tmp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_store(name: &str) -> LayoutStore {
        let dir = std::env::temp_dir().join(format!(
            "quenchlight-layout-test-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        LayoutStore::at(dir.join("layout.json"))
    }

    fn state(version: Option<usize>) -> DockAreaState {
        DockAreaState {
            version,
            ..Default::default()
        }
    }

    #[test]
    fn missing_file_loads_nothing() {
        assert!(temp_store("missing").load().is_none());
    }

    #[test]
    fn saved_layout_round_trips() -> io::Result<()> {
        let store = temp_store("round-trip");
        let saved = state(Some(LAYOUT_VERSION));
        store.save(&saved)?;
        assert_eq!(store.load(), Some(saved));
        Ok(())
    }

    #[test]
    fn other_version_is_ignored() -> io::Result<()> {
        let store = temp_store("version");
        store.save(&state(Some(LAYOUT_VERSION + 1)))?;
        assert!(store.load().is_none());
        Ok(())
    }

    #[test]
    fn corrupt_file_is_ignored() -> io::Result<()> {
        let store = temp_store("corrupt");
        let path = store
            .path()
            .map(Path::to_path_buf)
            .ok_or_else(|| io::Error::other("no path"))?;
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::write(&path, "{ not json")?;
        assert!(store.load().is_none());
        Ok(())
    }

    #[test]
    fn store_without_path_does_nothing() -> io::Result<()> {
        let store = LayoutStore { path: None };
        store.save(&state(Some(LAYOUT_VERSION)))?;
        assert!(store.load().is_none());
        Ok(())
    }
}
