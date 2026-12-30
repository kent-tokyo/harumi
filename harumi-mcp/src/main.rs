use std::ffi::OsString;
use std::io::{self, BufRead, Write};

// Declared before the modules so that they can use it.
macro_rules! get_required_string {
    ($params:expr, $key:expr) => {
        match $params.get($key).and_then(|p| p.as_str()) {
            Some(p) if !p.is_empty() => p,
            _ => return error_response("INVALID_PARAMS", &format!("{} cannot be empty", $key)),
        }
    };
}

mod extract;
mod protocol;
mod replace;
mod response;
mod tools;
mod validate;
mod write;

use extract::*;
use protocol::*;
use replace::*;
use response::*;
use tools::*;
use validate::*;
use write::*;

/// `--root <dir>` sets the folder that tool paths are relative to. Without it,
/// that is the directory the server was started in.
fn enter_root(args: impl IntoIterator<Item = OsString>) -> Result<(), String> {
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg != "--root" {
            return Err(format!("unknown argument: {}", arg.to_string_lossy()));
        }
        let dir = args.next().ok_or("--root needs a folder")?;
        std::env::set_current_dir(&dir)
            .map_err(|e| format!("cannot open folder {}: {e}", dir.to_string_lossy()))?;
    }
    Ok(())
}

fn main() {
    if let Err(message) = enter_root(std::env::args_os().skip(1)) {
        eprintln!("harumi-mcp: {message}");
        std::process::exit(2);
    }
    let stdin = io::stdin();
    let mut stdout = io::stdout().lock();

    for line in stdin.lock().lines().map_while(Result::ok) {
        if line.trim().is_empty() {
            continue;
        }
        if let Some(response) = handle_line(&line)
            && writeln!(stdout, "{response}")
                .and_then(|_| stdout.flush())
                .is_err()
        {
            break;
        }
    }
}

#[cfg(test)]
mod tests;
