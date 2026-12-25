#![windows_subsystem = "windows"]

mod render;
mod view;
mod window;

use std::process::ExitCode;
use win_tools::{actions, arrows, namespace};

fn main() -> ExitCode {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let result = if args.is_empty() {
        window::run()
    } else {
        actions::helper(&args)
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            window::alert(std::ptr::null_mut(), &error);
            ExitCode::FAILURE
        }
    }
}
