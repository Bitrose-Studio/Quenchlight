//! The debug adapters Quenchlight knows how to find and start.
//!
//! POC 5 supports lldb-dap only. The adapter for each language and platform,
//! and how it will be installed, is decided in
//! docs/decisions/0010-debug-adapters.md. As with language servers,
//! Quenchlight uses what the developer has installed for now.

use std::fmt;
use std::path::{Path, PathBuf};

use quenchlight_process::ProcessSpec;

use crate::session::AdapterConfig;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AdapterKind {
    /// LLVM's adapter, for C, C++ and Rust (formerly `lldb-vscode`).
    LldbDap,
}

impl AdapterKind {
    pub fn name(self) -> &'static str {
        match self {
            AdapterKind::LldbDap => "lldb-dap",
        }
    }

    /// The variable that overrides where the adapter is found.
    pub fn env_var(self) -> &'static str {
        match self {
            AdapterKind::LldbDap => "QUENCHLIGHT_LLDB_DAP",
        }
    }

    /// Find the adapter: the override variable, then `PATH`, then the places
    /// LLVM usually installs it.
    pub fn locate(self) -> Result<PathBuf, LocateError> {
        if let Some(path) = std::env::var_os(self.env_var()) {
            let path = PathBuf::from(path);
            return if path.is_file() {
                Ok(path)
            } else {
                Err(LocateError {
                    kind: self,
                    detail: format!(
                        "{} points to a missing file: {}",
                        self.env_var(),
                        path.display()
                    ),
                })
            };
        }
        let found = match self {
            AdapterKind::LldbDap => find_on_path("lldb-dap")
                .or_else(|| find_on_path("lldb-vscode"))
                .or_else(find_lldb_dap_installs),
        };
        found.ok_or_else(|| LocateError {
            kind: self,
            detail: format!(
                "not found on PATH or in known install locations; set {}",
                self.env_var()
            ),
        })
    }

    /// How to start the adapter at `program`.
    pub fn config(self, program: &Path) -> AdapterConfig {
        let mut spec = ProcessSpec::new(program);
        match self {
            AdapterKind::LldbDap => {
                // LLDB's DIA-based PDB reader is not built into the LLVM
                // release packages; without the native reader, line
                // breakpoints in MSVC-built C++ and Rust never resolve. LLVM
                // 22 makes the native reader the default (ADR 0010).
                if cfg!(windows) && std::env::var_os("LLDB_USE_NATIVE_PDB_READER").is_none() {
                    spec = spec.env("LLDB_USE_NATIVE_PDB_READER", "1");
                }
            }
        }
        AdapterConfig {
            name: self.name().to_owned(),
            adapter_id: self.name().to_owned(),
            spec,
        }
    }
}

impl fmt::Display for AdapterKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// An adapter binary could not be found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocateError {
    pub kind: AdapterKind,
    pub detail: String,
}

impl fmt::Display for LocateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.kind, self.detail)
    }
}

impl std::error::Error for LocateError {}

fn find_on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let file = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    };
    std::env::split_paths(&path)
        .map(|dir| dir.join(&file))
        .find(|candidate| candidate.is_file())
}

fn find_lldb_dap_installs() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if cfg!(windows) {
        for base in ["C:\\Program Files", "C:\\Program Files (x86)"] {
            candidates.push(Path::new(base).join("LLVM\\bin\\lldb-dap.exe"));
        }
    } else {
        // Debian and Ubuntu install versioned LLVMs side by side
        // (/usr/lib/llvm-18/bin/lldb-dap); prefer the newest.
        let mut versions: Vec<(u32, PathBuf)> = std::fs::read_dir("/usr/lib")
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                let version = name.strip_prefix("llvm-")?.parse().ok()?;
                Some((version, entry.path().join("bin/lldb-dap")))
            })
            .collect();
        versions.sort_by_key(|(version, _)| std::cmp::Reverse(*version));
        candidates.extend(versions.into_iter().map(|(_, path)| path));
        candidates.push(PathBuf::from("/usr/bin/lldb-dap"));
    }
    candidates.into_iter().find(|c| c.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_turns_on_the_native_pdb_reader() {
        let config = AdapterKind::LldbDap.config(Path::new("lldb-dap"));
        let native = config
            .spec
            .env
            .iter()
            .any(|(key, value)| key == "LLDB_USE_NATIVE_PDB_READER" && value == "1");
        // A value the developer set themselves is left alone.
        let expected = cfg!(windows) && std::env::var_os("LLDB_USE_NATIVE_PDB_READER").is_none();
        assert_eq!(native, expected);
        assert_eq!(config.adapter_id, "lldb-dap");
    }
}
