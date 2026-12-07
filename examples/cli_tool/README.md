# `cli_tool`

A full CLI application demonstrating `std.cli`, `std.console`, `std.fs`, `std.os`, `std.pkg`, and `std.str`.

## Usage

```bash
zev build examples/cli_tool
./examples/cli_tool/target/cli_tool --help
./examples/cli_tool/target/cli_tool --version
./examples/cli_tool/target/cli_tool greet --name zev
./examples/cli_tool/target/cli_tool inspect --file examples/cli_tool/zev.mod
./examples/cli_tool/target/cli_tool env
zev test examples/cli_tool
```
