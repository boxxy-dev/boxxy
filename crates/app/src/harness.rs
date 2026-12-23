//! Runs driven by Rune's tools (`--scene`, `--snap`, `--tree`, `--script`, `--playground`, …),
//! which skip Boxxy's own command line.

#![forbid(unsafe_code)]

use std::path::PathBuf;

use boxxy_sys_utils::CliDevOverrides;

pub(crate) fn is_harness_run() -> bool {
    std::env::args().skip(1).any(|arg| {
        matches!(
            arg.as_str(),
            "--snap"
                | "--tree"
                | "--scene"
                | "--list-scenes"
                | "--settle"
                | "--script"
                | "--playground"
                | "--list-stories"
        ) || arg.starts_with("--snap=")
            || arg.starts_with("--tree=")
            || arg.starts_with("--scene=")
            || arg.starts_with("--script=")
    })
}

/// Chooses the config directory. If no flag or variable names one, it is a clean temporary one, so
/// that a scene can never change the user's settings.
pub(crate) fn configure() {
    let mut overrides = parse(std::env::args().skip(1));
    boxxy_sys_utils::configure_dev_options(overrides.clone());
    if overrides.config_dir.is_none()
        && boxxy_sys_utils::get_config_dir() == boxxy_sys_utils::get_stable_config_dir()
    {
        overrides.ephemeral = true;
        overrides.instance = Some("harness".to_string());
        boxxy_sys_utils::configure_dev_options(overrides);
    }
    if boxxy_sys_utils::is_ephemeral_mode() {
        boxxy_sys_utils::prepare_dev_environment();
    }
}

fn parse(args: impl Iterator<Item = String>) -> CliDevOverrides {
    let mut found = CliDevOverrides::default();
    let mut args = args.peekable();
    while let Some(arg) = args.next() {
        let (name, inline) = match arg.split_once('=') {
            Some((name, value)) => (name, Some(value.to_string())),
            None => (arg.as_str(), None),
        };
        match name {
            "--dev" => found.dev = true,
            "--ephemeral" => found.ephemeral = true,
            "--debug-context" => found.debug_context = true,
            "--instance" | "--config-dir" => {
                let value = inline.or_else(|| args.next_if(|next| !next.starts_with("--")));
                if name == "--instance" {
                    found.instance = value;
                } else {
                    found.config_dir = value.map(PathBuf::from).filter(|p| p.is_absolute());
                    if found.config_dir.is_none() {
                        eprintln!("--config-dir needs an absolute path; ignoring it");
                    }
                }
            }
            _ => {}
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_flags_are_read_among_rune_flags() {
        let parse = |line: &str| parse(line.split_whitespace().map(str::to_string));
        for line in [
            "--config-dir /tmp/c --scene x",
            "--scene x --config-dir=/tmp/c",
        ] {
            assert_eq!(
                parse(line).config_dir,
                Some(PathBuf::from("/tmp/c")),
                "{line}"
            );
        }
        assert_eq!(parse("--scene x --config-dir relative").config_dir, None);
        assert_eq!(
            parse("--instance wt-1 --scene x").instance.as_deref(),
            Some("wt-1")
        );
        assert!(parse("--dev --scene x").dev && parse("--ephemeral --scene x").ephemeral);
        assert_eq!(parse("--scene x --snap a.png"), CliDevOverrides::default());
    }
}
