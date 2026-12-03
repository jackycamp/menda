# menda

Restart mendad:

```
cargo build --bins
kill -TERM "$(cat "$HOME/.menda/run/mendad.pid")"
cargo run
```

### Release build

```
cargo build --release --bins && cargo run --release
```
