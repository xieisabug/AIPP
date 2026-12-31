//! Standalone, no device or network access. Built with rustc, without Tauri.
use std::io::{self, BufRead};

#[path = "../../src-tauri/src/cua/dsl.rs"]
mod dsl;
#[path = "../../src-tauri/src/cua/shortcuts.rs"]
mod shortcuts;
use dsl::DslCommand::*;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Click, DoubleClick, RightClick, MiddleClick, Move, Drag, ScrollUp, ScrollDown,
    ScrollLeft, ScrollRight, Type, Key, Focus,
}

fn valid(line: &str, platform: &str) -> bool {
    let Some(cmd) = dsl::parse_dsl_line(line) else { return false };
    match cmd {
        Act { kind, value, .. } => {
            if platform == "x11" && !matches!(kind, Kind::Click | Kind::Focus | Kind::Type) {
                return false;
            }
            match kind {
                Kind::Key => value.is_some_and(|key| shortcuts::allowed(&key, platform == "macos")),
                Kind::Type => value.is_some_and(|v| !v.is_empty() && !v.chars().any(char::is_control)),
                _ => true,
            }
        }
        Screen { .. } => platform != "x11",
        _ => true,
    }
}

fn main() {
    let platform = std::env::args().nth(1).expect("target platform");
    assert!(matches!(platform.as_str(), "windows" | "macos" | "x11"));
    for line in io::stdin().lock().lines() {
        println!("{}", valid(&line.unwrap(), &platform));
    }
}
