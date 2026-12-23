//! Everyday programs that show how the system is doing, for [`super::read_only`].
//!
//! Most of them can also change things, so each one lists the subcommands and flags that only
//! show something. An unknown flag makes the command ask.

/// Whether `program` with `args` only reports. `false` for programs that are not listed here.
pub(super) fn is_report(program: &str, args: &[String]) -> bool {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let args = args.as_slice();
    match program {
        // Services and logs
        "systemctl" => verb(
            args,
            &[
                "status",
                "is-active",
                "is-enabled",
                "is-failed",
                "list-units",
                "list-unit-files",
                "list-timers",
                "list-sockets",
                "list-dependencies",
                "cat",
            ],
            &[
                "--user",
                "--system",
                "--no-pager",
                "--all",
                "-a",
                "--failed",
                "--type",
                "-t",
                "--state",
                "-l",
                "--full",
                "-n",
                "--lines",
                "--plain",
                "--no-legend",
            ],
        ),
        "journalctl" => flags(
            args,
            "ubnpkexrSUgotq",
            &[
                "--user",
                "--no-pager",
                "--since",
                "--until",
                "--unit",
                "--user-unit",
                "--priority",
                "--lines",
                "--boot",
                "--grep",
                "--output",
                "--dmesg",
                "--reverse",
                "--disk-usage",
                "--list-boots",
                "--catalog",
                "--identifier",
                "--quiet",
            ],
        ),
        "dmesg" => flags(
            args,
            "HTkxel",
            &["--human", "--ctime", "--level", "--nopager"],
        ),
        "coredumpctl" => verb(args, &["list", "info"], &["--no-pager", "-r", "-n"]),

        // Software
        "flatpak" => verb(
            args,
            &[
                "list",
                "info",
                "remotes",
                "history",
                "ps",
                "search",
                "remote-ls",
            ],
            &[
                "--app",
                "--runtime",
                "--user",
                "--system",
                "--columns",
                "-d",
                "--show-details",
                "--updates",
                "-a",
                "--all",
            ],
        ),
        "pacman" | "yay" | "paru" => match args.split_first() {
            Some((op, rest)) => {
                (matches!(*op, "-Ss" | "-Ssq" | "-Si")
                    || op
                        .strip_prefix("-Q")
                        .is_some_and(|m| only(m, "qiklsedtmnuogc")))
                    && no_flags(rest)
            }
            None => false,
        },
        "apt" | "apt-cache" => verb(
            args,
            &["list", "show", "search", "policy", "depends", "rdepends"],
            &[
                "--installed",
                "--upgradable",
                "--upgradeable",
                "-a",
                "--all-versions",
            ],
        ),
        "dpkg" => match args.split_first() {
            Some((op, rest)) => {
                matches!(
                    *op,
                    "-l" | "-L" | "-s" | "-S" | "--list" | "--listfiles" | "--status" | "--search"
                ) && no_flags(rest)
            }
            None => false,
        },
        "rpm" => match args.split_first() {
            Some((op, rest)) => {
                op.strip_prefix("-q").is_some_and(|m| only(m, "aildfRc")) && no_flags(rest)
            }
            None => false,
        },
        "dnf" => verb(
            args,
            &["list", "info", "search", "repolist"],
            &["--installed", "--available", "--upgrades", "-q", "--quiet"],
        ),
        "snap" => verb(args, &["list", "info", "find", "version"], &["--all"]),

        // Containers. `inspect` and `top` can print the environment, which often holds passwords.
        "docker" | "podman" => match args {
            ["stats", rest @ ..] => {
                rest.contains(&"--no-stream") && flags(rest, "a", &["--no-stream", "--format"])
            }
            ["system", "df"] => true,
            [
                "container" | "image" | "volume" | "network",
                "ls",
                rest @ ..,
            ]
            | [
                "ps" | "images" | "version" | "info" | "port" | "logs",
                rest @ ..,
            ] => flags(
                rest,
                "aqsnt",
                &[
                    "--all",
                    "--quiet",
                    "--size",
                    "--format",
                    "--filter",
                    "--tail",
                    "--since",
                    "--until",
                    "--timestamps",
                    "--no-trunc",
                    "--last",
                ],
            ),
            _ => false,
        },

        // Network
        "ip" => {
            let start = args.iter().take_while(|a| a.starts_with('-')).count();
            let (options, rest) = args.split_at(start);
            options.iter().all(|o| {
                matches!(
                    *o,
                    "-4" | "-6" | "-br" | "-brief" | "-c" | "-s" | "-o" | "-j" | "-h" | "-d"
                )
            }) && match rest {
                [object] => IP_OBJECTS.contains(object),
                [object, "show" | "list" | "ls", ..] => IP_OBJECTS.contains(object),
                ["route" | "r", "get", ..] => true,
                _ => false,
            }
        }
        "ss" => flags(args, "tulnpaeixsmorH46", &[]),
        "nmcli" => match args {
            []
            | [
                "general" | "g" | "radio" | "r" | "device" | "dev" | "d" | "connection" | "con"
                | "c",
            ]
            | ["general" | "g" | "device" | "dev" | "d", "status"]
            | ["device" | "dev" | "d", "wifi"]
            | ["device" | "dev" | "d", "wifi", "list"] => true,
            [
                "device" | "dev" | "d" | "connection" | "con" | "c",
                "show",
                rest @ ..,
            ] => no_flags(rest),
            _ => false,
        },
        "iw" => matches!(
            args,
            ["dev"] | ["dev", _, "link" | "info"] | ["dev", _, "station", "dump"]
        ),
        "rfkill" => matches!(args, [] | ["list"]),
        "bluetoothctl" => matches!(args, ["devices" | "show"] | ["info", _]),
        "ping" => args.iter().any(|a| a.starts_with("-c")) && flags(args, "cWiqn46", &[]),
        "dig" => flags(args, "x", &[]) && !args.is_empty(),
        "resolvectl" => {
            matches!(args, [] | ["status" | "query" | "statistics", ..]) && no_flags(args)
        }

        // Hardware, power and sound
        "sensors" => flags(args, "Aufj", &[]),
        "nvidia-smi" => args.iter().all(|a| {
            matches!(*a, "-L" | "-q")
                || ["--query-gpu=", "--query-compute-apps=", "--format="]
                    .iter()
                    .any(|flag| a.starts_with(flag))
        }),
        "upower" => matches!(args, ["-e" | "-d" | "--enumerate" | "--dump"] | ["-i", _]),
        "powerprofilesctl" => matches!(args, [] | ["get" | "list"]),
        "brightnessctl" => matches!(args, ["get" | "g" | "info" | "i"]),
        "wpctl" => matches!(args, ["status"] | ["get-volume" | "inspect", _]),
        "pactl" => match args {
            ["info"] => true,
            ["list", rest @ ..] => no_flags(rest),
            [get, _] => matches!(
                *get,
                "get-sink-volume" | "get-sink-mute" | "get-source-volume"
            ),
            [get] => matches!(*get, "get-default-sink" | "get-default-source"),
            _ => false,
        },
        "playerctl" => matches!(args, ["status" | "metadata"]),

        // Desktop and system settings
        "timedatectl" => matches!(args, [] | ["status" | "show" | "list-timezones"]),
        "hostnamectl" | "localectl" => matches!(args, [] | ["status"]),
        "loginctl" => matches!(args, [] | ["list-sessions" | "list-users"]),
        "gsettings" => matches!(
            args,
            ["get" | "range" | "describe", _, _]
                | ["list-schemas"]
                | ["list-keys" | "list-recursively", _]
        ),
        "gnome-extensions" => verb(args, &["list", "info"], &["--enabled", "--disabled"]),
        "xdg-mime" => matches!(args, ["query", "default" | "filetype", _]),
        "xdg-settings" => matches!(args, ["get", _]),
        "xrandr" => matches!(args, [] | ["-q" | "--query"]),
        "fastfetch" | "lsmod" => args.is_empty(),

        // Processes
        "ps" => ps(args),
        "top" => {
            let has = |letter| {
                args.iter()
                    .any(|a| a.starts_with('-') && a.contains(letter))
            };
            has('b') && has('n') && flags(args, "bnowcHi", &[])
        }

        // Finding files prints names only, as long as nothing is done with them.
        "find" => args
            .iter()
            .filter(|a| a.starts_with('-'))
            .all(|a| FIND_TESTS.contains(a) || only(&a[1..], "0123456789")),
        "command" => matches!(args, ["-v", name] if !name.starts_with('-')),
        _ => false,
    }
}

const IP_OBJECTS: &[&str] = &[
    "addr", "address", "a", "link", "l", "route", "r", "neigh", "n", "rule",
];

const FIND_TESTS: &[&str] = &[
    "-type",
    "-name",
    "-iname",
    "-path",
    "-ipath",
    "-size",
    "-mtime",
    "-mmin",
    "-atime",
    "-amin",
    "-ctime",
    "-newer",
    "-empty",
    "-user",
    "-group",
    "-perm",
    "-maxdepth",
    "-mindepth",
    "-xdev",
    "-mount",
    "-not",
    "-o",
    "-a",
    "-or",
    "-and",
    "-print",
    "-print0",
    "-printf",
    "-ls",
    "-prune",
];

/// `ps` prints the environment of processes, and the keys in it, for an `e` without a dash.
fn ps(args: &[&str]) -> bool {
    args.iter().all(|arg| {
        if let Some(flag) = arg.strip_prefix('-') {
            // `-auxe` is read as `auxe`.
            let dashless = flag.contains('x') && flag.contains('e');
            return (only(flag, "efFlLaAxujHTopCwy") && !dashless) || flag.starts_with("-sort");
        }
        only(arg, "auxfwlj")
            || only(arg, "0123456789,")
            || (arg.contains(',') && !arg.contains("env"))
    })
}

fn only(text: &str, allowed: &str) -> bool {
    text.chars().all(|c| allowed.contains(c))
}

fn no_flags(args: &[&str]) -> bool {
    !args.iter().any(|arg| arg.starts_with('-'))
}

/// Every flag is one of the `short` letters, maybe joined and with a number, or one of `long`.
fn flags(args: &[&str], short: &str, long: &[&str]) -> bool {
    args.iter().filter(|arg| arg.starts_with('-')).all(|arg| {
        if arg.starts_with("--") {
            return long.contains(&arg.split_once('=').map_or(*arg, |(name, _)| name));
        }
        arg[1..]
            .chars()
            .all(|c| short.contains(c) || c.is_ascii_digit() || c == '-')
    })
}

/// The first word that is not a flag is one of `verbs`, and every flag is one of `known`.
fn verb(args: &[&str], verbs: &[&str], known: &[&str]) -> bool {
    let (given, words): (Vec<&str>, Vec<&str>) = args.iter().partition(|arg| arg.starts_with('-'));
    words.first().is_some_and(|word| verbs.contains(word))
        && given
            .iter()
            .all(|flag| known.contains(&flag.split_once('=').map_or(*flag, |(name, _)| name)))
}
