//! The power buttons' commands. GPUI-free.

use std::process::Command;

/// Runs `command` (program and arguments, no shell) and waits for it.
pub fn run(command: &[String]) -> Result<(), String> {
    let (program, args) = command
        .split_first()
        .ok_or_else(|| "no command configured".to_owned())?;
    let status = Command::new(program)
        .args(args)
        .status()
        .map_err(|error| format!("{program}: {error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{program} failed ({status})"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_success_and_failure() {
        assert_eq!(run(&["true".to_owned()]), Ok(()));
        assert!(run(&["false".to_owned()]).is_err());
        assert!(run(&["/nonexistent/lichen".to_owned()]).is_err());
        assert!(run(&[]).is_err());
    }
}
