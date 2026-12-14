//! lichen: a graphical greeter for greetd, in the style of bark.

mod auth;
mod backdrop;
mod clock;
mod config;
mod dither;
mod power;
mod sessions;
mod state;
mod theme;
mod ui;
mod wallpaper;

use auth::{Greetd, Simulated, Transport};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

const USAGE: &str = "\
usage: lichen [--preview] [--config <path>]

  --preview        run in a window with simulated logins instead of greetd
                   (any user, password \"lichen\"; try the users \"otp\" and
                   \"expired\" too)
  --config <path>  read this config instead of /etc/lichen/config.toml
  --help           show this
  --version        show lichen's version";

struct Args {
    preview: bool,
    config: PathBuf,
}

fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Option<Args>, String> {
    let mut parsed = Args {
        preview: false,
        config: PathBuf::from(config::DEFAULT_PATH),
    };
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--preview" => parsed.preview = true,
            "--config" => {
                parsed.config = args
                    .next()
                    .map(PathBuf::from)
                    .ok_or("--config needs a path")?;
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(None);
            }
            "-V" | "--version" => {
                println!("lichen {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    Ok(Some(parsed))
}

fn main() -> ExitCode {
    let args = match parse_args(std::env::args().skip(1)) {
        Ok(Some(args)) => args,
        Ok(None) => return ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("lichen: {error}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };

    // A greeter that refuses to start locks everyone out, so a broken
    // config falls back to the defaults instead.
    let config = config::load(&args.config).unwrap_or_else(|error| {
        eprintln!("lichen: config ignored, using defaults: {error}");
        config::Config::default()
    });

    let transport: Box<dyn Transport> = if args.preview {
        Box::new(Simulated::new(Duration::from_millis(400)))
    } else if let Some(greetd) = Greetd::from_env() {
        Box::new(greetd)
    } else {
        eprintln!("lichen: GREETD_SOCK is not set; run it from greetd, or try --preview");
        return ExitCode::FAILURE;
    };

    let settings = ui::Settings {
        config,
        hostname: clock::hostname(),
        preview: args.preview,
    };
    gpui_platform::application().run(move |cx| ui::open(settings, transport, cx));
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Option<Args>, String> {
        parse_args(args.iter().map(|arg| (*arg).to_owned()))
    }

    #[test]
    fn parses_arguments() -> Result<(), String> {
        let args = parse(&[])?.ok_or("no args")?;
        assert!(!args.preview);
        assert_eq!(args.config, PathBuf::from("/etc/lichen/config.toml"));

        let args = parse(&["--preview", "--config", "/tmp/l.toml"])?.ok_or("no args")?;
        assert!(args.preview);
        assert_eq!(args.config, PathBuf::from("/tmp/l.toml"));

        assert!(parse(&["--config"]).is_err());
        assert!(parse(&["--frobnicate"]).is_err());
        Ok(())
    }
}
