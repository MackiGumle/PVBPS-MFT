//! What `mft-tree.exe` does when started without arguments (e.g. double-clicked): ask a few
//! questions, turn the answers into ordinary command-line arguments, and run those. Elevation
//! is requested only for actions that read the volume.

use std::io::{self, BufRead, Write};

use crate::algo::ALGORITHMS;
use crate::winutil;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Action {
    Scan,
    Run,
    List,
}

impl Action {
    const ALL: [(Action, &'static str); 3] = [
        (Action::Scan, "Scan: size summary of the volume"),
        (Action::Run, "Swarm run (dry run: nothing is written to your files)"),
        (Action::List, "List algorithms, parameters and metrics"),
    ];

    pub fn needs_admin(self) -> bool {
        self != Action::List
    }
}

/// The command-line arguments (without the program name) for the menu's answers.
pub fn args_for(action: Action, volume: &str, algo: &str, epochs: usize, encrypt: bool) -> Vec<String> {
    let s = |v: &str| v.to_string();
    match action {
        Action::Scan => vec![s("scan"), s(volume)],
        Action::Run => {
            let mut args = vec![s("run"), s(volume), s("--algo"), s(algo), s("--epochs"), epochs.to_string()];
            if encrypt { args.push(s("--encrypt")); }
            args
        },
        Action::List => vec![s("list")],
    }
}

fn ask(prompt: &str, default: &str) -> String {
    print!("{prompt} [{default}]: ");
    let _ = io::stdout().flush();
    let mut line = String::new();
    let _ = io::stdin().lock().read_line(&mut line);
    let line = line.trim();
    if line.is_empty() { default.to_string() } else { line.to_string() }
}

pub fn pause() {
    ask("\nPress Enter to exit", "");
}

/// Asks the questions. Returns the arguments to run, or `None` if they were already handed to
/// an elevated copy of this program (or that failed and was reported).
pub fn interactive() -> Option<Vec<String>> {
    println!("mft-tree: NTFS file tree scanner with a swarm over the treemap\n");
    let drives = winutil::ntfs_drives();
    println!("NTFS volumes: {}", drives.join("  "));
    let default_vol = if drives.iter().any(|d| d == "C:") { "C:" } else { drives.first().map_or("C:", |d| d) };
    let volume = ask("Volume", default_vol).to_uppercase();

    println!();
    for (i, (_, label)) in Action::ALL.iter().enumerate() {
        println!("  {}) {label}", i + 1);
    }
    let action = loop {
        match ask("Choice", "1").parse::<usize>() {
            Ok(n) if (1..=Action::ALL.len()).contains(&n) => break Action::ALL[n - 1].0,
            _ => println!("Please enter 1-{}.", Action::ALL.len()),
        }
    };

    let (mut algo, mut epochs, mut encrypt) = (String::from("soma"), 50, false);
    if action == Action::Run {
        let names: Vec<_> = ALGORITHMS.iter().map(|a| a.name()).collect();
        algo = ask(&format!("Algorithm ({})", names.join(", ")), "soma");
        epochs = ask("Epochs", "50").parse().unwrap_or(50);
        let enc = ask("Encrypt files? [n]", "n").to_lowercase();
        encrypt = enc == "y" || enc == "yes";
    }
    let args = args_for(action, &volume, &algo, epochs, encrypt);

    if action.needs_admin() && !winutil::is_elevated() {
        println!("\nReading the volume needs administrator rights; asking Windows (UAC)...");
        let mut elevated = vec!["--pause".to_string()];
        elevated.extend(args);
        match winutil::relaunch_elevated(&elevated) {
            Ok(()) => println!("Continuing in the new window."),
            Err(e) => {
                println!("Not started: {e}.");
                pause();
            }
        }
        return None;
    }
    println!();
    Some(args)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_become_regular_arguments() {
        assert_eq!(args_for(Action::Scan, "D:", "soma", 50, false), ["scan", "D:"]);
        assert_eq!(args_for(Action::Run, "C:", "firefly", 80, true), ["run", "C:", "--algo", "firefly", "--epochs", "80", "--encrypt"]);
        assert_eq!(args_for(Action::List, "C:", "soma", 50, false), ["list"]);
        assert!(Action::Scan.needs_admin() && Action::Run.needs_admin() && !Action::List.needs_admin());
    }
}
