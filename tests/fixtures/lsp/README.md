# Language-server fixtures

Small projects for `cargo run -p quenchlight-lsp --example lsp_probe`. Each has one
deliberate error (`totl` instead of `total`) that the probe fixes and breaks again,
a `greet` function defined in a second file (go-to-definition), and a `greeter`
value whose members the probe completes.

| Folder | Server | Project file |
|---|---|---|
| `cpp` | clangd | `compile_flags.txt` |
| `csharp` | Roslyn Language Server | `Fixture.csproj` (run `dotnet restore` first; the probe does) |
| `rust` | rust-analyzer | `Cargo.toml` (its own workspace) |

Do not fix the error in the files: the probe relies on it.
