# Hashbrowny (`hsb`)

**Hashbrowny** (`hsb`, scripts: `.hsb`) is a cross-platform scripting language and interactive shell written in pure structured English with real OS-level streaming pipelines.

## Quick Examples

```text
please set x to 10
find text "error" in "app.log" then sort lines saving output to "out.txt"

set files to files matching "src/**/*.rs"
for each file in files do
    show "Inspecting {file}"
end
```

## Building & Running

```bash
# Launch interactive `hsb >` shell
cargo run

# Run a `.hsb` script
cargo run -- examples/showcase.hsb

# Execute an inline structured English command
cargo run -- -c 'set x to 10; show "x is {x}"'

# Install system-wide on Linux (/usr/local/bin/hsb + desktop launcher + SVG icon)
./installers/linux/install.sh
```
