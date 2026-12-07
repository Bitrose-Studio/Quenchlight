# Project-model fixtures

One small project per project system, for the unit tests in `quenchlight-project-model` and for
`cargo run --release -p quenchlight-build --example project_probe -- --build`.

| Folder | Project system | Modules | Targets |
|---|---|---|---|
| `cmake` | CMake | project `Fixture` | `greeter` (library), `fixture_app`, `greeter_test` |
| `cargo` | Cargo workspace (its own, not Quenchlight's) | `fixture-core`, `fixture-app` | a library and a binary |
| `dotnet` | .NET solution | `App` (exe, references `Lib`), `Lib` | one per project |
| `unreal` | Unreal Engine 5.8 | `Fixture` (runtime), `FixtureTools` (editor, in a plugin) | `FixtureEditor`, `Fixture`, `FixtureServer` |
| `godot` | Godot 4.7 | autoload `Settings` | main scene, two export presets |

The Unreal fixture is written for these tests and contains no Epic Games content. Building it
needs UE 5.8 and compiles the modules into `Binaries` and `Intermediate`, which are ignored.

`godot/scripts/probe.gd` holds a deliberate error for the GDScript language-server probe
(`cargo run --release -p quenchlight-lsp --example lsp_probe -- godot`). No scene uses it, so
the project still runs. Do not fix it.

Build output (`build`, `target`, `bin`, `obj`, `.godot`, Unreal's folders) is ignored by Git.
