# Changelog

## 0.1.0
- Initial release of Zev language support for VS Code.
- TextMate syntax highlighting for `.zev` files (keywords, types, attributes, nested block comments, strings, numbers, builtins, operators).
- Language configuration (comments, brackets, auto-closing/surrounding pairs, indentation rules).
- Code snippets (`main`, `fn`, `test`, `struct`, `enum`, `region`, `for`, `match`).
- Live diagnostics via `zev check <file> --error-format=json` (error codes `Z0xxx–Z3xxx` + help hints).
- Document formatting via `zev fmt` (`Shift+Alt+F` / format-on-save).
- `▶ Run` / `✓ Test` CodeLens above `fn main()` and `@test` functions, plus editor title buttons.
- Commands (`Zev: Run File`, `Zev: Run Tests`, `Zev: Check File`) and settings (`zev.path`, `zev.release`, `zev.checkOnSave`).
- Extension and `.zev` language icons (`assets/zev.png`).
