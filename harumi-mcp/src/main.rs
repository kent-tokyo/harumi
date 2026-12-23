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

fn main() {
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
