use std::process::ExitCode;

fn main() -> ExitCode {
    if std::env::args_os().nth(1).is_some() {
        eprintln!(
            "usage: nvstraps-rebar-macos-helper (no arguments; it is started by NvStrapsReBar and speaks JSON lines on stdin/stdout)"
        );
        return ExitCode::from(2);
    }
    run()
}

#[cfg(target_os = "macos")]
fn run() -> ExitCode {
    use nvstraps_linux_helper::serve::serve;
    use nvstraps_macos_helper::{effective_user_is_root, nvram::Nvram};

    let mut store = match Nvram::open() {
        Ok(store) => store,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };
    match serve(
        std::io::stdin().lock(),
        std::io::stdout().lock(),
        effective_user_is_root(),
        &mut store,
    ) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn run() -> ExitCode {
    eprintln!("nvstraps-rebar-macos-helper runs on macOS only");
    ExitCode::from(2)
}
