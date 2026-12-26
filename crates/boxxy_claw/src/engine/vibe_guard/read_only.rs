//! Commands that only look at things, which `sys_shell_exec` may run without asking.
//!
//! This is a list of what is known to be harmless. Whatever it does not know is not blocked:
//! the user is asked instead.

use super::is_safe_dev_pseudo_path;
use super::reports::is_report;
use super::shell_lexer::{
    SubcommandSegment, has_unquoted_glob, has_unsafe_shell_expansion, split_shell_segments,
    tokenize_subcommand,
};
use boxxy_core_toolbox::blacklist::{is_path_blacklisted, load_blacklist};
use boxxy_core_toolbox::utils::resolve_path;
use std::path::Path;

/// Print file contents or facts, and never write whatever the flags.
const READERS: &[&str] = &[
    "cat",
    "head",
    "tail",
    "wc",
    "df",
    "nl",
    "tac",
    "cut",
    "tr",
    "realpath",
    "readlink",
    "basename",
    "dirname",
    "sha256sum",
    "md5sum",
    "which",
    "whereis",
    "file",
    "findmnt",
    "lsblk",
    "lspci",
    "lsusb",
    "id",
    "groups",
    "free",
    "pgrep",
    "pidof",
    "vmstat",
    "who",
    "w",
    "last",
];

/// Print names and sizes but no contents, so a pattern may stand for any file.
const LISTERS: &[&str] = &["ls", "du", "stat"];

/// Print facts about the system. Their arguments are only accepted as flags.
const SYSTEM_INFO: &[&str] = &["pwd", "whoami", "uname", "uptime", "nproc", "lscpu", "true"];

/// Tools that may be asked for their version and nothing else.
const VERSIONED: &[&str] = &[
    "cargo", "rustc", "git", "node", "npm", "pnpm", "yarn", "bun", "python", "python3", "pip",
    "ruby", "go", "java", "gcc", "clang", "make", "cmake", "docker", "podman",
];

/// Whether `command`, started in `cwd`, only reads, and nothing the blacklist protects.
#[must_use]
pub fn is_read_only_command(command: &str, cwd: &str) -> bool {
    if has_unsafe_shell_expansion(command) {
        return false;
    }
    let Some(segments) = split_shell_segments(command) else {
        return false;
    };
    // A `cd` may fail or run in a subshell, so paths have to be harmless in every folder the
    // command may be in.
    let mut dirs = vec![cwd.to_string()];
    for seg in &segments {
        let Some((tokens, redirects)) = tokenize_subcommand(&seg.raw) else {
            return false;
        };
        if !redirects.iter().all(|to| is_safe_dev_pseudo_path(to)) {
            return false;
        }
        let Some((program, args)) = tokens.split_first() else {
            return false;
        };
        if program == "cd" {
            let [target] = args else { return false };
            if target.starts_with('-') || !is_readable(target, &dirs) {
                return false;
            }
            let moved: Vec<_> = dirs.iter().map(|dir| resolve_path(dir, target)).collect();
            dirs.extend(moved);
            continue;
        }
        if !is_reader(program, args, &dirs, seg) {
            return false;
        }
    }
    !segments.is_empty()
}

/// Whether `program` with `args`, the words of `seg`, only reads in whichever of `dirs` it runs.
pub(in crate::engine) fn is_reader(
    program: &str,
    args: &[String],
    dirs: &[String],
    seg: &SubcommandSegment,
) -> bool {
    let (flags, values): (Vec<&str>, Vec<&str>) = args
        .iter()
        .map(String::as_str)
        .partition(|arg| arg.starts_with('-') && arg.len() > 1);
    let piped = seg.piped_from_previous;
    match program {
        "echo" => true,
        // `-v` sets a variable, such as `PATH`.
        "printf" => !args.first().is_some_and(|arg| arg.starts_with("-v")),
        "git" => is_reading_git(args),
        // The first value is the pattern: `-e` and `-f`, which make it a file, are not accepted, and
        // an unquoted wildcard could put file names in its place.
        "grep" => {
            values.split_first().is_some_and(|(_, files)| {
                (piped || !files.is_empty()) && files.iter().all(|file| is_readable(file, dirs))
            }) && !has_unquoted_glob(&seg.raw)
                && flags
                    .iter()
                    .all(|f| !f.starts_with("--") && !f.contains(['r', 'R', 'f', 'e', 'd', 'D']))
        }
        // Without a file they only filter what another command printed.
        "sort" | "uniq" => {
            piped
                && values.is_empty()
                && flags
                    .iter()
                    .all(|f| !f.starts_with("--") && !f.contains(['o', 'T', 'S']))
        }
        "date" => flags.is_empty() && values.iter().all(|v| v.starts_with('+')),
        _ if SYSTEM_INFO.contains(&program) => values.is_empty(),
        // `-C` compiles a magic file.
        "file"
            if flags
                .iter()
                .any(|f| f.contains(['C', 'm']) || f.starts_with("--")) =>
        {
            false
        }
        _ if LISTERS.contains(&program) => {
            flags.iter().all(|f| !f.starts_with("--files0"))
                && values
                    .iter()
                    .all(|value| value.contains(['*', '?', '[']) || is_readable(value, dirs))
        }
        _ if READERS.contains(&program) => {
            flags.iter().all(|f| !f.starts_with("--files0"))
                && values.iter().all(|value| is_readable(value, dirs))
        }
        _ => {
            is_report(program, args)
                || VERSIONED.contains(&program)
                    && matches!(args, [only] if matches!(only.as_str(), "--version" | "-V"))
        }
    }
}

fn is_reading_git(args: &[String]) -> bool {
    let args = match args {
        [first, rest @ ..] if first == "--no-pager" => rest,
        _ => args,
    };
    let Some((sub, rest)) = args.split_first() else {
        return false;
    };
    // Paths outside the repository turn `git diff` into a reader of any file, `--output` writes
    // and `--ext-diff` runs a program. Git accepts shortened flags.
    let harmless = rest.iter().all(|arg| {
        !arg.starts_with(['/', '~'])
            && !arg.contains("../")
            && arg != ".."
            && !["--ou", "--ext", "--no-i", "--cont"]
                .iter()
                .any(|flag| arg.starts_with(flag))
    });
    let only = |allowed: &[&str]| rest.iter().all(|arg| allowed.contains(&arg.as_str()));
    match sub.as_str() {
        "status" | "diff" | "log" | "show" | "blame" | "ls-files" | "rev-parse" | "describe"
        | "shortlog" => harmless,
        "branch" => only(&["-a", "-r", "-v", "-vv", "--all", "--list", "--show-current"]),
        "remote" => only(&["-v"]),
        "tag" => only(&["-l", "--list"]),
        "stash" => matches!(rest, [list] if list == "list"),
        "--version" => rest.is_empty(),
        _ => false,
    }
}

/// Whether `path` is plain enough to know what it names, and not protected in any of `dirs`.
fn is_readable(path: &str, dirs: &[String]) -> bool {
    if path.contains(['*', '?', '[']) || (path.starts_with('~') && !is_home_path(path)) {
        return false;
    }
    let rules = load_blacklist();
    dirs.iter().all(|dir| {
        let path = resolve_path(dir, path);
        // `/proc/<pid>/environ` holds the API keys.
        !(path.ends_with("environ") || is_path_blacklisted(Path::new(&path), &rules))
    })
}

fn is_home_path(path: &str) -> bool {
    path == "~" || path.starts_with("~/")
}

#[cfg(test)]
mod tests {
    use super::is_read_only_command;

    #[test]
    fn looking_around_needs_no_approval() {
        for command in [
            "git status",
            "git --no-pager diff --stat HEAD~2..HEAD",
            "git log --oneline -5 | head -3",
            "git branch -a && git remote -v",
            "ls -la src",
            "cat Cargo.toml 2>/dev/null | grep -n name",
            "cd crates && ls",
            "du -sh . ; df -h",
            "uname -a",
            "date +%F",
            "cargo --version",
            "printf 'BUILD_OK'",
            "ls | sort | uniq -c",
            "grep -n version Cargo.toml",
            "grep -A3 '^[package]' Cargo.toml 2>/dev/null",
            "ls | grep -E '[.]rs$'",
            "ls -lh /usr/bin/ls; echo ---; cat /usr/share/wayland-sessions/a.desktop; echo ---still-there---; grep -E '^(Name|Exec)=' /usr/share/wayland-sessions/b.desktop",
        ] {
            assert!(is_read_only_command(command, "/tmp/project"), "{command}");
        }
    }

    #[test]
    fn everyday_questions_need_no_approval() {
        for command in [
            "du -sh ~/* ~/.[!.]* 2>/dev/null | sort -rh | head -20",
            "df -h && lsblk -o NAME,SIZE,MOUNTPOINT",
            "find ~ -xdev -type f -size +500M -mtime -7",
            "systemctl --user --failed --no-pager list-units",
            "systemctl status bluetooth",
            "journalctl -b -1 -p err --no-pager -n 50",
            "journalctl -xeu NetworkManager --since '1 hour ago' | tail -40",
            "flatpak list --app --columns=name,size",
            "pacman -Qdtq",
            "pacman -Ss firefox",
            "apt list --upgradable",
            "dpkg -l | grep -i nvidia",
            "docker ps -a --format '{{.Names}}'",
            "docker stats --no-stream",
            "docker logs --tail 50 web",
            "ip a; ip -br link show; ip route get 1.1.1.1",
            "nmcli device wifi list",
            "ping -c 4 1.1.1.1",
            "ss -tulpn",
            "dig +short example.com",
            "sensors",
            "free -h; uptime",
            "ps aux --sort=-%mem | head",
            "ps -eo pid,comm,%cpu --sort=-%cpu",
            "top -bn1 | head -20",
            "nvidia-smi --query-gpu=name,temperature.gpu --format=csv",
            "timedatectl",
            "wpctl status",
            "gsettings get org.gnome.desktop.interface color-scheme",
            "command -v ffmpeg",
            "which python3",
        ] {
            assert!(is_read_only_command(command, "/tmp/project"), "{command}");
        }
    }

    #[test]
    fn the_same_programs_ask_when_they_change_or_reveal_something() {
        for command in [
            "systemctl restart bluetooth",
            "systemctl status restart -H host",
            "systemctl --user stop x",
            "journalctl --vacuum-size=1M",
            "journalctl --vacuum-time 1d",
            "journalctl --rotate",
            "journalctl --cursor-file=x",
            "dmesg -C",
            "flatpak uninstall --unused",
            "flatpak update",
            "pacman -Syu",
            "pacman -Rns x",
            "pacman -Qq --config x",
            "apt install x",
            "apt list -o Dir::Etc=x",
            "dpkg -i x.deb",
            "rpm -e x",
            "docker rm web",
            "docker system prune",
            "docker inspect web",
            "docker -H host ps",
            "docker stats",
            "ip link set wlan0 down",
            "ip a add 10.0.0.1/24 dev lo",
            "ip a s",
            "ip -b file",
            "nmcli device disconnect wlan0",
            "nmcli connection show --show-secrets home",
            "nmcli radio wifi off",
            "ping 1.1.1.1",
            "ss -K dst 1.1.1.1",
            "ss -D dump",
            "dig -f names.txt",
            "sensors -s",
            "nvidia-smi -r",
            "nvidia-smi -f out",
            "ps auxe",
            "ps -auxe",
            "docker top web auxe",
            "ps eww 1",
            "cat /proc/self/environ",
            "top",
            "timedatectl set-time 10:00",
            "hostnamectl hostname evil",
            "wpctl set-volume 1 50%",
            "gsettings set a b c",
            "find . -exec rm x +",
            "find . -fprint out",
            "find . -type f -delete",
            "file -C -m magic",
            "command rm x",
            "kill 1",
        ] {
            assert!(!is_read_only_command(command, "/tmp/project"), "{command}");
        }
    }

    #[test]
    fn everything_else_asks() {
        for command in [
            "",
            "cargo test",
            "rm -rf target",
            "ls > files.txt",
            "ls; rm x",
            "ls & rm x",
            "cat $(which ls)",
            "echo $OPENAI_API_KEY",
            "FOO=1 ls",
            "/tmp/evil/ls",
            "env",
            "printenv",
            "git push",
            "git -c core.pager=x status",
            "git branch -D main",
            "git stash",
            "git diff --output=x",
            "git log --outp=x",
            "git diff --ext-diff",
            "git diff --no-index /dev/null x",
            "git diff a ~/.ssh/id_rsa",
            "git remote add x y",
            "sort -o x y",
            "ls | sort -ox",
            "ls | uniq - out",
            "grep -r password /home",
            "ls | grep -rn x",
            "grep x",
            "grep -r x src",
            "grep -f patterns Cargo.toml",
            "grep -e x Cargo.toml",
            "grep x *",
            "ls | grep *",
            "date -s 2020-01-01",
            "hostname evil",
            "cargo --version --config x",
            "find . -delete",
            "sudo ls",
        ] {
            assert!(!is_read_only_command(command, "/tmp/project"), "{command}");
        }
    }

    #[test]
    fn protected_files_ask_however_they_are_reached() {
        for command in [
            "cat /etc/shadow",
            "cat ~/.ssh/id_rsa",
            "cat ~/.ssh/id_*",
            "cat ~root/.ssh/id_rsa",
            "cat ../../../../etc/shadow",
            "grep root /etc/shadow",
            "grep x Cargo.toml ~/.ssh/id_rsa",
            "grep x /proc/self/environ",
            "grep '' ~/.ssh/id_rsa",
            "ls | grep \"\" ~/.ssh/id_rsa",
            "ls | grep ~/.ssh/*",
            "cd ~/.ssh && grep x id_rsa",
            "cd ~/.ssh && cat id_rsa",
            "cd /nowhere || cat id_rsa",
            "cd / && cat etc/shadow",
        ] {
            assert!(
                !is_read_only_command(command, "/home/someone/.ssh"),
                "{command}"
            );
        }
    }
}
