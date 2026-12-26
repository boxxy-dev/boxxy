# Boxxy

**A self-improving Linux terminal powered by AI characters.**

![Boxxy](https://i.imgur.com/Z0hVqaZ.png)

Boxxy is a full terminal emulator with an agentic AI layer — **BoxxyClaw** — built directly into it. Unlike chat-window add-ons, BoxxyClaw has eyes on your shell, reads your terminal buffer, remembers your preferences, and can autonomously fix broken dependencies, manage system configs, and run your scripts. Just press `Ctrl+/` and you're in.

### For your code projects

- **Follows your project's rules.** Characters read `AGENTS.md` by themselves, and the sidebar shows which files are in use.
- **Long builds and dev servers keep running.** A character goes on with its work, comes back when the build is done, and reads the server's log when something breaks. You can see and stop these commands in the sidebar.
- **Asks only once.** "Always allow cargo test here" remembers a command for that one project. You can take it back in Preferences.

---

## Install

**Native**
```bash
curl -sSf https://raw.githubusercontent.com/boxxy-dev/boxxy/main/scripts/install.sh | sh
```

**Flatpak**
```bash
curl -O https://boxxy-dev.github.io/boxxy-flatpak-remote/boxxy.gpg && \
  flatpak remote-add --user --if-not-exists --gpg-import=boxxy.gpg \
  boxxy https://boxxy-dev.github.io/boxxy-flatpak-remote/repo && \
  flatpak install --user boxxy dev.boxxy.BoxxyTerminal
```

**NixOS** *(Nix Flake)*
```bash
nix profile install github:boxxy-dev/boxxy
```
<sub>Try without installing: <code>nix run github:boxxy-dev/boxxy</code> · Flake input: <code>github:boxxy-dev/boxxy</code></sub>

<sub>Desktop panel companions: <a href="https://github.com/boxxy-dev/gnome-shell-boxxy-companion">GNOME Shell Extension ↗</a> · <a href="https://github.com/boxxy-dev/cosmic-boxxy-companion">COSMIC Desktop Applet ↗</a></sub>

---

## Architecture

Boxxy splits a GPU-rendered [Rune](https://github.com/anomalyco/rune) frontend from a host-privileged D-Bus daemon so running shells, character sessions, and reminders survive window closes and Flatpak sandboxing.

| Crate | Role |
| :--- | :--- |
| `boxxy-app` / `boxxy-window` | Native Rune UI, tabs, splits, frosted glass, and custom theme engine |
| `boxxy-vte` | Lock-free pure-Rust terminal engine with GPU rendering, Kitty graphics, and OSC 7/8/133 |
| `boxxy-agent` | Host D-Bus daemon managing persistent PTY ring buffers, character claims, and Dream Cycles |
| `boxxy-claw` | Per-pane actor engine for characters, FTS5 memory recall, skills, swarm tools, and approvals |
| `boxxy-ai-core` / `boxxy-mcp` | Unified multi-provider LLM & OAuth layer (`rig`) plus lazy-boot Stdio/HTTP MCP client |

---

## Documentation

Full docs at **[boxxy.dev](https://boxxy.dev)**

- [Getting Started](https://boxxy.dev/getting-started)
- [How It Works](https://boxxy.dev/how-it-works)
- [Supported Providers](https://boxxy.dev/providers)
- [Characters](https://boxxy.dev/characters)
- [Skills](https://boxxy.dev/skills)
- [MCP Support](https://boxxy.dev/mcp)
- [Boxxy Theme API](https://boxxy.dev/theme-api)
- [Development](https://boxxy.dev/development)

---

## License

MIT
