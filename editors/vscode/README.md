# Zev Language Support for Visual Studio Code

Official language extension for **[Zev](https://github.com/zev-lang/zev)** — a memory-safe, zero-dependency systems programming language that compiles directly to native machine code (Linux x86-64/ARM64, macOS x86-64/ARM64, Windows x86-64).

## Features

| Feature | Description |
|---|---|
| **Syntax Highlighting** | Full TextMate grammar for `.zev` files: keywords, `ref`/`mut`/`as`, `@test` attributes, nested `/* */` comments, strings with escapes, hex/bin/float/int literals, primitive & user types, builtins, and operators. |
| **Live Diagnostics** | Runs `zev check <file> --error-format=json` on open and save, showing inline squiggles with stable `Z0xxx–Z3xxx` error codes and help hints. |
| **Formatting** | Formats `.zev` files via `zev fmt` (`Shift+Alt+F` or format-on-save), preserving unsaved edits. |
| **CodeLens & Actions** | Clickable **▶ Run** above `fn main()` and **✓ Test** above `@test` functions, plus toolbar buttons in the editor title bar. |
| **Snippets** | Fast templates for `main`, `fn`, `test`, `struct`, `enum`, `region`, `for`, and `match`. |
| **Icons & Language Config** | Custom `zev.png` icon, smart bracket/quote auto-closing, comment toggling, and brace indentation rules. |

## Requirements

Syntax highlighting, snippets, and bracket matching work out of the box.

For **live diagnostics**, **formatting**, **Run**, and **Test**, install the `zev` compiler and make sure it is available on your `PATH` (or configure `zev.path` in VS Code Settings).

## Settings

| Setting | Default | Description |
|---|---|---|
| `zev.path` | `"zev"` | Path to the `zev` compiler executable. |
| `zev.release` | `false` | Pass `--release` when running or testing `.zev` files. |
| `zev.checkOnSave` | `true` | Run `zev check --error-format=json` automatically on save. |

## Commands

Open the Command Palette (`Ctrl+Shift+P` / `Cmd+Shift+P`):

- **Zev: Run File** — run the active `.zev` file in the integrated terminal.
- **Zev: Run Tests** — run all `@test` functions in the active `.zev` file.
- **Zev: Check File** — run diagnostics on the active `.zev` file.

## Snippets

| Prefix | Expands to |
|---|---|
| `main` | `fn main() -> i64 { ... return 0 }` |
| `fn` | Function declaration with return type |
| `test` | `@test fn test_...() -> i64` |
| `struct` | Struct definition |
| `enum` | Tagged enum definition |
| `region` | Lexical `region r { ... }` arena block |
| `for` | `for i in 0..n { ... }` loop |
| `match` | Exhaustive `match` expression |

## Installation

### From `.vsix`
```bash
code --install-extension editors/vscode/zev-lang-0.1.0.vsix
```

### Development
```bash
# Run in an Extension Development Host
code --extensionDevelopmentPath="$(pwd)/editors/vscode"

# Repackage
cd editors/vscode
npx @vscode/vsce package --no-dependencies
```

## License

MIT — see [LICENSE](LICENSE).
