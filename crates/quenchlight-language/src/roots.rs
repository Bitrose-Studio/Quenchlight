//! Which folder a language server should treat as the workspace for a file.

use std::path::{Path, PathBuf};

use quenchlight_lsp::ServerKind;

/// The workspace root for `file`, or `None` when the server cannot work
/// without a project (rust-analyzer needs a `Cargo.toml`, Roslyn a solution or
/// project file).
///
/// The search goes up from the file's folder and stops at the repository
/// root (the first folder holding `.git`).
pub fn find_root(kind: ServerKind, file: &Path) -> Option<PathBuf> {
    let file = std::path::absolute(file).ok()?;
    let ancestors: Vec<&Path> = {
        let mut list = Vec::new();
        for dir in file.ancestors().skip(1) {
            list.push(dir);
            if dir.join(".git").exists() {
                break;
            }
        }
        list
    };
    let has = |dir: &Path, name: &str| dir.join(name).is_file();
    let has_extension = |dir: &Path, extensions: &[&str]| {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .any(|entry| {
                entry
                    .path()
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| extensions.iter().any(|x| e.eq_ignore_ascii_case(x)))
            })
    };

    match kind {
        ServerKind::Clangd => {
            let configured = ancestors.iter().find(|dir| {
                has(dir, "compile_commands.json")
                    || has(dir, "compile_flags.txt")
                    || has(dir, ".clangd")
                    || has_extension(dir, &["uproject"])
            });
            let cmake = ancestors
                .iter()
                .rev()
                .find(|dir| has(dir, "CMakeLists.txt"));
            // clangd also works without a compilation database (with default
            // flags), so fall back to the file's folder.
            configured
                .or(cmake)
                .or(ancestors.first())
                .map(|dir| dir.to_path_buf())
        }
        ServerKind::RustAnalyzer => {
            let manifests: Vec<&&Path> = ancestors
                .iter()
                .filter(|dir| has(dir, "Cargo.toml"))
                .collect();
            let is_workspace = |dir: &Path| {
                std::fs::read_to_string(dir.join("Cargo.toml"))
                    .is_ok_and(|text| text.lines().any(|l| l.trim() == "[workspace]"))
            };
            manifests
                .iter()
                .find(|dir| is_workspace(dir))
                .or(manifests.first())
                .map(|dir| dir.to_path_buf())
        }
        ServerKind::Roslyn => ancestors
            .iter()
            .find(|dir| has_extension(dir, &["sln", "slnx"]))
            .or_else(|| ancestors.iter().find(|dir| has_extension(dir, &["csproj"])))
            .map(|dir| dir.to_path_buf()),
        // The Godot editor serves one project: the folder with project.godot.
        ServerKind::Godot => ancestors
            .iter()
            .find(|dir| has(dir, "project.godot"))
            .map(|dir| dir.to_path_buf()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixtures() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/lsp")
    }

    fn same(a: &Path, b: &Path) -> bool {
        std::path::absolute(a).ok() == std::path::absolute(b).ok()
            || a.canonicalize().ok() == b.canonicalize().ok()
    }

    #[test]
    fn fixture_roots() {
        let f = fixtures();
        let root = find_root(ServerKind::Clangd, &f.join("cpp/main.cpp")).expect("cpp root");
        assert!(same(&root, &f.join("cpp")));
        let root = find_root(ServerKind::Roslyn, &f.join("csharp/Program.cs")).expect("cs root");
        assert!(same(&root, &f.join("csharp")));
        // The fixture is its own Cargo workspace inside the Quenchlight one.
        let root =
            find_root(ServerKind::RustAnalyzer, &f.join("rust/src/main.rs")).expect("rs root");
        assert!(same(&root, &f.join("rust")));
        let godot = f.join("../project/godot");
        let root = find_root(ServerKind::Godot, &godot.join("scripts/probe.gd")).expect("gd root");
        assert!(same(&root, &godot));
    }

    #[test]
    fn crate_inside_a_workspace_uses_the_workspace() {
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/lib.rs");
        let root = find_root(ServerKind::RustAnalyzer, &file).expect("root");
        assert!(same(
            &root,
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
        ));
    }

    #[test]
    fn csharp_without_a_project_has_no_root() {
        let dir = std::env::temp_dir().join(format!("ql-roots-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        assert_eq!(find_root(ServerKind::Roslyn, &dir.join("Loose.cs")), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
