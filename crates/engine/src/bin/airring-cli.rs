//! Console build of AirRing's headless scanner (`airring.exe --cli ...`
//! runs the same code from the GUI binary). See `airring-cli --help` and
//! SPEC.md §1.3.

fn main() {
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    std::process::exit(airring_engine::run_cli(&args));
}
