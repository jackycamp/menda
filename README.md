# menda

Run the Menda desktop:

```
cargo run
```

Menda runs the local service inside the desktop process. The service listens on
`~/.menda/run/menda.sock` by default. Open the desktop before running `menda ipc`
or sending reports from a session. These commands do not start a service.

If an older `mendad` still owns the data directory, stop that process before you
open Menda. Keep the data directory and the existing `run/mendad.lock` file.

## Release build

```
cargo build --release --bin menda
./target/release/menda
```
