//! Wayland sessions from their desktop entries, and how greetd starts one.
//! GPUI-free.

use std::collections::HashSet;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

/// A session a user can log in to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    /// The desktop entry's file name without `.desktop`, e.g. `niri`.
    pub id: String,
    /// What the selector shows.
    pub name: String,
    /// The command line, already split into arguments.
    pub exec: Vec<String>,
    /// `DesktopNames`, for `XDG_CURRENT_DESKTOP`.
    pub desktop_names: Vec<String>,
}

impl Session {
    /// The `cmd` and `env` of greetd's `start_session` for this session.
    ///
    /// greetd joins `cmd` with spaces and runs it with `/bin/sh -c`, so each
    /// argument is quoted for the shell here.
    pub fn launch(&self) -> (Vec<String>, Vec<String>) {
        let cmd = self.exec.iter().map(|arg| shell_quote(arg)).collect();
        let desktop = if self.desktop_names.is_empty() {
            self.id.clone()
        } else {
            self.desktop_names.join(":")
        };
        let env = vec![
            "XDG_SESSION_TYPE=wayland".to_owned(),
            format!("XDG_SESSION_DESKTOP={}", self.id),
            format!("XDG_CURRENT_DESKTOP={desktop}"),
        ];
        (cmd, env)
    }
}

/// `wayland-sessions` under each `$XDG_DATA_DIRS` entry, most important
/// first, with the spec's default when it is unset.
pub fn default_directories() -> Vec<PathBuf> {
    let data_dirs = env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|dirs| !dirs.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".to_owned());
    data_dirs
        .split(':')
        .filter(|dir| !dir.is_empty())
        .map(|dir| Path::new(dir).join("wayland-sessions"))
        .collect()
}

/// Every usable session in `directories`, sorted by name. An id found in
/// more than one directory is taken from the first, as the XDG spec says.
pub fn discover(directories: &[PathBuf]) -> Vec<Session> {
    let mut seen = HashSet::new();
    let mut sessions = Vec::new();

    for directory in directories {
        let Ok(entries) = fs::read_dir(directory) else {
            continue;
        };
        let mut paths: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "desktop"))
            .collect();
        paths.sort();

        for path in paths {
            let Some(id) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            if !seen.insert(id.to_owned()) {
                continue;
            }
            // A hidden entry still shadows the same id further down.
            if let Ok(text) = fs::read_to_string(&path)
                && let Some(session) = parse(id, &text)
            {
                sessions.push(session);
            }
        }
    }

    sessions.sort_by_key(|session| session.name.to_lowercase());
    sessions
}

/// The index of the session whose id or name is `wanted` (ignoring case).
pub fn find(sessions: &[Session], wanted: &str) -> Option<usize> {
    sessions.iter().position(|session| {
        session.id.eq_ignore_ascii_case(wanted) || session.name.eq_ignore_ascii_case(wanted)
    })
}

/// Reads one desktop entry. `None` for hidden entries, entries without a
/// usable `Exec`, and entries whose absolute `TryExec` is missing.
///
/// A relative `TryExec` is not checked: the greeter's `PATH` is not the
/// user's, so a miss would say nothing about whether the session works.
pub fn parse(id: &str, text: &str) -> Option<Session> {
    let mut in_entry = false;
    let (mut name, mut exec, mut try_exec, mut names) = (None, None, None, Vec::new());
    let (mut hidden, mut application) = (false, true);

    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = unescape(value.trim());
        match key.trim() {
            "Name" => name = Some(value),
            "Exec" => exec = Some(value),
            "TryExec" => try_exec = Some(value),
            "DesktopNames" => {
                names = value
                    .split(';')
                    .filter(|name| !name.is_empty())
                    .map(str::to_owned)
                    .collect();
            }
            "Hidden" | "NoDisplay" => hidden |= value == "true",
            "Type" => application = value == "Application",
            _ => {}
        }
    }

    if hidden || !application {
        return None;
    }
    if let Some(try_exec) = try_exec
        && Path::new(&try_exec).is_absolute()
        && !Path::new(&try_exec).is_file()
    {
        return None;
    }
    let exec = split_exec(&exec?)?;
    Some(Session {
        id: id.to_owned(),
        name: name.unwrap_or_else(|| id.to_owned()),
        exec,
        desktop_names: names,
    })
}

/// Undoes the escapes the spec allows in any string value.
fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('s') => out.push(' '),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some(other) => {
                // `\\`, and the backslashes of the Exec quoting rules, which
                // `split_exec` still needs.
                if other != '\\' {
                    out.push('\\');
                }
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// Splits an `Exec` value into arguments: double quotes group, a backslash
/// inside them escapes `"`, `` ` ``, `$` and `\`, and field codes (`%f`,
/// `%U`, ...) are dropped since a session takes no files. `None` when the
/// quoting is unbalanced or nothing is left.
pub fn split_exec(exec: &str) -> Option<Vec<String>> {
    let mut args = Vec::new();
    let mut current = String::new();
    let (mut quoted, mut started) = (false, false);
    let mut chars = exec.chars().peekable();

    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                started = true;
            }
            '\\' if quoted => current.push(chars.next()?),
            ' ' | '\t' if !quoted => {
                if started {
                    args.push(std::mem::take(&mut current));
                    started = false;
                }
            }
            '%' if !quoted => {
                // `%%` is a literal `%`; any other field code expands to
                // nothing, since a session takes no files or URLs.
                if chars.next()? == '%' {
                    current.push('%');
                    started = true;
                }
            }
            _ => {
                current.push(c);
                started = true;
            }
        }
    }
    if quoted {
        return None;
    }
    if started && !current.is_empty() {
        args.push(current);
    }
    (!args.is_empty()).then_some(args)
}

/// Quotes `arg` for `/bin/sh` when it holds anything but plain characters.
pub fn shell_quote(arg: &str) -> String {
    let plain = !arg.is_empty()
        && arg
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_@%+=:,./-".contains(&byte));
    if plain {
        arg.to_owned()
    } else {
        format!("'{}'", arg.replace('\'', r"'\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str, text: &str) -> Option<Session> {
        parse(id, text)
    }

    #[test]
    fn reads_a_plain_entry() {
        let niri = session(
            "niri",
            "[Desktop Entry]\nName=Niri\nComment=A compositor\nExec=niri-session\n\
             Type=Application\nDesktopNames=niri;\n",
        );
        assert_eq!(
            niri,
            Some(Session {
                id: "niri".to_owned(),
                name: "Niri".to_owned(),
                exec: vec!["niri-session".to_owned()],
                desktop_names: vec!["niri".to_owned()],
            })
        );
    }

    #[test]
    fn skips_hidden_and_broken_entries() {
        assert_eq!(
            session("a", "[Desktop Entry]\nName=A\nExec=a\nHidden=true\n"),
            None
        );
        assert_eq!(
            session("a", "[Desktop Entry]\nName=A\nExec=a\nNoDisplay=true\n"),
            None
        );
        assert_eq!(session("a", "[Desktop Entry]\nName=A\n"), None);
        assert_eq!(session("a", "[Desktop Entry]\nName=A\nExec=\"a\n"), None);
        assert_eq!(
            session("a", "[Desktop Entry]\nName=A\nExec=a\nType=Link\n"),
            None
        );
        assert_eq!(
            session(
                "a",
                "[Desktop Entry]\nExec=a\nTryExec=/nonexistent/lichen/a\n"
            ),
            None
        );
    }

    #[test]
    fn relative_try_exec_is_not_checked() {
        assert!(session("a", "[Desktop Entry]\nExec=a\nTryExec=no-such-program\n").is_some());
    }

    #[test]
    fn ignores_other_groups_and_comments() {
        let text = "# comment\n[Desktop Action x]\nExec=wrong\n[Desktop Entry]\n\
                    # Exec=commented\nExec=right\n[Other]\nName=Wrong\n";
        let entry = session("right", text);
        assert_eq!(
            entry.as_ref().map(|s| s.exec.clone()),
            Some(vec!["right".to_owned()])
        );
        // No Name: the id stands in.
        assert_eq!(entry.map(|s| s.name), Some("right".to_owned()));
    }

    #[test]
    fn splits_exec_lines() {
        assert_eq!(
            split_exec("sway --unsupported-gpu %U"),
            Some(vec!["sway".to_owned(), "--unsupported-gpu".to_owned()])
        );
        assert_eq!(
            split_exec(r#""/opt/My Session/run" -c "say \"hi\" \$HOME" 100%%"#),
            Some(vec![
                "/opt/My Session/run".to_owned(),
                "-c".to_owned(),
                r#"say "hi" $HOME"#.to_owned(),
                "100%".to_owned(),
            ])
        );
        assert_eq!(split_exec("   "), None);
        assert_eq!(split_exec("%f"), None);
        assert_eq!(split_exec("\"unterminated"), None);
    }

    #[test]
    fn unescapes_string_values() {
        assert_eq!(unescape(r"a\sb\\c"), r"a b\c");
        // Exec quoting escapes survive for `split_exec`.
        assert_eq!(unescape(r#"\"x\""#), r#"\"x\""#);
    }

    #[test]
    fn quotes_for_the_shell() {
        assert_eq!(shell_quote("niri-session"), "niri-session");
        assert_eq!(
            shell_quote("/nix/store/x-niri/bin/niri"),
            "/nix/store/x-niri/bin/niri"
        );
        assert_eq!(shell_quote("My Session"), "'My Session'");
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
        assert_eq!(shell_quote("$HOME"), "'$HOME'");
        assert_eq!(shell_quote(""), "''");
    }

    #[test]
    fn launch_sets_the_session_environment() {
        let sway = Session {
            id: "sway".to_owned(),
            name: "Sway".to_owned(),
            exec: vec!["sway".to_owned(), "--config".to_owned(), "a b".to_owned()],
            desktop_names: vec!["sway".to_owned(), "wlroots".to_owned()],
        };
        let (cmd, env) = sway.launch();
        assert_eq!(cmd, ["sway", "--config", "'a b'"]);
        assert_eq!(
            env,
            [
                "XDG_SESSION_TYPE=wayland",
                "XDG_SESSION_DESKTOP=sway",
                "XDG_CURRENT_DESKTOP=sway:wlroots",
            ]
        );

        let bare = Session {
            desktop_names: Vec::new(),
            ..sway
        };
        assert!(
            bare.launch()
                .1
                .contains(&"XDG_CURRENT_DESKTOP=sway".to_owned())
        );
    }

    #[test]
    fn discovers_in_order_with_shadowing() -> Result<(), std::io::Error> {
        let root = env::temp_dir().join(format!("lichen-sessions-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (first, second) = (root.join("first"), root.join("second"));
        fs::create_dir_all(&first)?;
        fs::create_dir_all(&second)?;

        fs::write(
            first.join("niri.desktop"),
            "[Desktop Entry]\nName=Niri\nExec=niri-session\n",
        )?;
        fs::write(
            first.join("gone.desktop"),
            "[Desktop Entry]\nName=Gone\nExec=x\nHidden=true\n",
        )?;
        fs::write(first.join("notes.txt"), "not a session")?;
        fs::write(
            second.join("niri.desktop"),
            "[Desktop Entry]\nName=Shadowed\nExec=old\n",
        )?;
        fs::write(
            second.join("gone.desktop"),
            "[Desktop Entry]\nName=Gone\nExec=x\n",
        )?;
        fs::write(
            second.join("cage.desktop"),
            "[Desktop Entry]\nName=cage\nExec=cage foot\n",
        )?;

        let sessions = discover(&[first, root.join("missing"), second]);
        let names: Vec<_> = sessions.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["cage", "Niri"]);
        assert_eq!(find(&sessions, "niri"), Some(1));
        assert_eq!(find(&sessions, "CAGE"), Some(0));
        assert_eq!(find(&sessions, "gone"), None);

        fs::remove_dir_all(&root)?;
        Ok(())
    }
}
