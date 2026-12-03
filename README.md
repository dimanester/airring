# AirRing

AirRing is a free, open-source Wi-Fi analyzer for Windows that draws the
airspace as a ring: the 2.4, 5 and 6 GHz bands go around a circle, and
every access point is a hill over the channels it occupies, as tall as its
signal is strong. Next to the ring are a table of access points (name,
BSSID and vendor, channel and width, signal, security, Wi-Fi generation),
a signal history graph and a channel recommendation for your own router.
It needs no administrator rights and does not use the network at all: it
only reads the list of access points that Windows already keeps. It is a
single portable `.exe`, in English and Ukrainian, and a sibling of
[RingScan](https://github.com/dimanester/ringscan) (disk usage) and
[LanRing](https://github.com/dimanester/lanring) (LAN scanner).

**Status: in development.** Nothing is released yet. The design is in
[SPEC.md](SPEC.md).

## Build from source

AirRing is written in Rust and cross-compiled for Windows from Linux or
WSL with mingw-w64. `rust-toolchain.toml` pins the compiler; rustup
installs it on first use.

```bash
sudo apt install gcc-mingw-w64-x86-64                      # linker and windres
cargo build --release --locked --target x86_64-pc-windows-gnu -p airring
# -> target/x86_64-pc-windows-gnu/release/airring.exe (single portable exe)
```

`.cargo/config.toml` links statically with mingw-w64 (no extra DLLs) and
sets `scripts/winrun.sh` as the runner, so `cargo run` / `cargo test` with
`--target x86_64-pc-windows-gnu` execute on the Windows host when building
from WSL.

## License

[MIT](LICENSE) © 2026 Dmytro Nesterenko
