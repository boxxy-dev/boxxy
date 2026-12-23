use crate::actions::ActionContext;
use crate::actions::version::full_version_str;
use crate::output::{OutputFormat, print_json};
use anyhow::Result;
use boxxy_agent::cli_ops;
use boxxy_claw_protocol::character_loader::validate_character_package_dir;
use boxxy_claw_protocol::skill_loader::{SkillSource, diagnose_skills_dir};
use boxxy_mcp::config::{McpServerConfig, McpTransport};
use boxxy_settings::{ModelConfigState, Settings};
use boxxy_sys_utils::env::PROVIDER_ENV_KEY_MAP;
use boxxy_themes::app_theme::diagnose_themes_dir;
use clap::Args;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

mod assets;

#[derive(Args, Debug, Clone, Default)]
#[command(about = "Validate config files, themes, characters, MCP servers, and daemon health")]
pub struct DoctorArgs {
    /// Emit diagnostic report as JSON.
    #[arg(long)]
    pub json: bool,

    /// Permanently delete orphaned cache files and assets reported under "Cache & Assets".
    #[arg(long)]
    pub clean: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CheckLevel {
    Ok,
    Warn,
    Fail,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiagnosticCheck {
    pub id: &'static str,
    pub label: &'static str,
    pub level: CheckLevel,
    pub summary: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub details: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct DoctorReport {
    pub version: &'static str,
    pub instance_mode: String,
    pub app_id: &'static str,
    pub agent_bus_name: &'static str,
    pub config_dir: PathBuf,
    pub database_path: PathBuf,
    pub checks: Vec<DiagnosticCheck>,
    pub ok: bool,
}

pub fn run(ctx: &ActionContext, args: &DoctorArgs) -> Result<ExitCode> {
    ctx.apply_dev_overrides();

    let config_dir = boxxy_sys_utils::get_config_dir();
    let db_path = config_dir.join("boxxyclaw").join("boxxy.db");
    let instance_mode = match (
        boxxy_sys_utils::instance_id(),
        boxxy_sys_utils::is_ephemeral_mode(),
    ) {
        (None, _) => "stable".to_string(),
        (Some(slug), true) => format!("ephemeral ({slug})"),
        (Some(slug), false) => format!("dev ({slug})"),
    };

    let mut checks = Vec::with_capacity(11);

    // 1. Config directory & SQLite database check
    checks.push(check_paths(&config_dir, &db_path));

    // 2. settings.json strict JSON syntax + schema check
    let (settings_check, loaded_settings) = check_settings_file(&config_dir);
    checks.push(settings_check);
    // A missing settings.json means no background is configured, but an unreadable one must
    // never be treated that way, or the active background would look like an orphan.
    let active_background = if !config_dir.join("settings.json").exists() {
        Ok(None)
    } else if let Some(s) = &loaded_settings {
        Ok(s.background_image_path.as_deref().and_then(|p| {
            Path::new(p)
                .file_name()
                .and_then(|n| n.to_str())
                .map(str::to_owned)
        }))
    } else {
        Err("settings.json could not be read".to_string())
    };
    let mut settings = loaded_settings.unwrap_or_default();

    // Merge host environment API keys into our local copy so model readiness matches GUI launch
    apply_local_env_keys(&mut settings);

    // 3. Custom keybindings (keybindings.toml) validation
    checks.push(check_keybindings_file(&config_dir.join("keybindings.toml")));

    // 4. Community themes (.toml) validation
    checks.push(check_community_themes(&config_dir.join("themes")));

    // 5. Characters catalog (CHARACTER.toml) validation
    checks.push(check_characters(
        &config_dir.join("boxxyclaw").join("characters"),
    ));

    // 6. Claw skills (Skills v2 manifest.toml + SKILL.md & local skills) validation
    checks.push(check_skills(&config_dir.join("boxxyclaw").join("skills")));

    // 7. MCP servers configuration & command/URL sanity check
    checks.push(check_mcp_servers(&settings.mcp_servers));

    // 6. AI Models & API Key readiness
    checks.push(check_models(&settings));

    // 7. Shell integration check
    checks.push(check_shell_integration());

    // 8. Host daemon (`boxxy-agent`) D-Bus & binary check
    checks.push(check_agent_daemon(ctx, &config_dir));

    // 9. Orphaned cache files and assets (deleted only with `--clean`)
    let load_generated = |names: &[String]| {
        ctx.run_async(async {
            let db = boxxy_db::Db::open_read_only(&db_path).await?;
            let referenced = db.store().find_referenced_names(names).await;
            db.pool().close().await;
            referenced
        })
        .map_err(|e| format!("conversation database unavailable ({e:#})"))
    };
    let scan = assets::scan_assets(
        &config_dir,
        std::time::SystemTime::now(),
        load_generated,
        active_background,
    );
    let clean_report = args.clean.then(|| assets::clean_assets(&config_dir, &scan));
    checks.push(assets::check_assets(&scan, clean_report.as_ref()));

    let has_failures = checks.iter().any(|c| c.level == CheckLevel::Fail);
    let report = DoctorReport {
        version: full_version_str(),
        instance_mode,
        app_id: boxxy_sys_utils::app_id(),
        agent_bus_name: boxxy_sys_utils::agent_bus_name(),
        config_dir,
        database_path: db_path,
        checks,
        ok: !has_failures,
    };

    match ctx.format(args.json) {
        OutputFormat::Json => print_json(&report)?,
        OutputFormat::Human => render_human_report(ctx, &report),
    }

    Ok(if report.ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

fn check_paths(config_dir: &Path, db_path: &Path) -> DiagnosticCheck {
    let mut details = Vec::new();
    if config_dir.exists() {
        if !config_dir.is_dir() {
            return DiagnosticCheck {
                id: "paths",
                label: "Paths & Storage",
                level: CheckLevel::Fail,
                summary: format!(
                    "Config path '{}' exists but is not a directory.",
                    config_dir.display()
                ),
                details,
            };
        }
        let db_state = if db_path.is_file() {
            "SQLite database present"
        } else {
            "SQLite database not created yet (created on first Claw session)"
        };
        DiagnosticCheck {
            id: "paths",
            label: "Paths & Storage",
            level: CheckLevel::Ok,
            summary: format!("{} ({db_state})", config_dir.display()),
            details,
        }
    } else {
        details.push(format!(
            "Directory '{}' will be initialized on first launch.",
            config_dir.display()
        ));
        DiagnosticCheck {
            id: "paths",
            label: "Paths & Storage",
            level: CheckLevel::Ok,
            summary: format!("{} (clean / not yet created)", config_dir.display()),
            details,
        }
    }
}

fn check_settings_file(config_dir: &Path) -> (DiagnosticCheck, Option<Settings>) {
    let path = config_dir.join("settings.json");
    if !path.exists() {
        return (
            DiagnosticCheck {
                id: "settings",
                label: "Settings File",
                level: CheckLevel::Ok,
                summary: "Using defaults (settings.json not yet written)".to_string(),
                details: Vec::new(),
            },
            None,
        );
    }

    let raw = match std::fs::read_to_string(&path) {
        Ok(s) => s,
        Err(e) => {
            return (
                DiagnosticCheck {
                    id: "settings",
                    label: "Settings File",
                    level: CheckLevel::Fail,
                    summary: format!("Failed to read {}: {e}", path.display()),
                    details: Vec::new(),
                },
                None,
            );
        }
    };

    match serde_json::from_str::<Settings>(&raw) {
        Ok(s) => (
            DiagnosticCheck {
                id: "settings",
                label: "Settings File",
                level: CheckLevel::Ok,
                summary: format!(
                    "Valid JSON (app theme: '{}', terminal palette: '{}')",
                    s.app_theme_id, s.theme
                ),
                details: Vec::new(),
            },
            Some(s),
        ),
        Err(e) => (
            DiagnosticCheck {
                id: "settings",
                label: "Settings File",
                level: CheckLevel::Fail,
                summary: format!("Malformed JSON in {}: {e}", path.display()),
                details: Vec::new(),
            },
            None,
        ),
    }
}

fn check_keybindings_file(path: &Path) -> DiagnosticCheck {
    if !path.exists() {
        return DiagnosticCheck {
            id: "keybindings",
            label: "Custom Keybindings",
            level: CheckLevel::Ok,
            summary: "Using built-in default shortcuts (no keybindings.toml)".to_string(),
            details: Vec::new(),
        };
    }

    let loaded = boxxy_keybindings::store::load_overrides_from_path(path);
    if loaded.warnings.is_empty() {
        DiagnosticCheck {
            id: "keybindings",
            label: "Custom Keybindings",
            level: CheckLevel::Ok,
            summary: format!(
                "Valid TOML ({} customized shortcut(s))",
                loaded.overrides.len()
            ),
            details: Vec::new(),
        }
    } else {
        let details = loaded
            .warnings
            .iter()
            .map(|w| format!("{}: {}", w.key, w.message))
            .collect();
        DiagnosticCheck {
            id: "keybindings",
            label: "Custom Keybindings",
            level: CheckLevel::Warn,
            summary: format!("{} warning(s) in {}", loaded.warnings.len(), path.display()),
            details,
        }
    }
}

pub(crate) fn check_community_themes(themes_dir: &Path) -> DiagnosticCheck {
    if !themes_dir.is_dir() {
        return DiagnosticCheck {
            id: "themes",
            label: "Community Themes",
            level: CheckLevel::Ok,
            summary: "No custom themes directory yet (seeded on launch)".to_string(),
            details: Vec::new(),
        };
    }

    let diagnostics = diagnose_themes_dir(themes_dir);
    let mut v2_count = 0usize;
    let mut v1_count = 0usize;
    let mut warnings = Vec::new();
    let mut errors = Vec::new();

    for diag in diagnostics {
        warnings.extend(diag.warnings);
        if let Some(err) = diag.error {
            errors.push(err);
        } else if diag.is_legacy_v1 {
            v1_count += 1;
        } else {
            v2_count += 1;
        }
    }

    let valid_count = v2_count + v1_count;

    if !errors.is_empty() {
        let error_count = errors.len();
        let mut details = errors;
        details.extend(warnings);
        DiagnosticCheck {
            id: "themes",
            label: "Community Themes",
            level: CheckLevel::Fail,
            summary: format!(
                "{error_count} invalid theme(s), {valid_count} valid ({v2_count} v2, {v1_count} legacy v1)"
            ),
            details,
        }
    } else if !warnings.is_empty() {
        DiagnosticCheck {
            id: "themes",
            label: "Community Themes",
            level: CheckLevel::Warn,
            summary: format!(
                "{valid_count} valid theme(s) ({v2_count} v2, {v1_count} legacy v1) with {} warning(s)",
                warnings.len()
            ),
            details: warnings,
        }
    } else {
        DiagnosticCheck {
            id: "themes",
            label: "Community Themes",
            level: CheckLevel::Ok,
            summary: if valid_count == 0 {
                "0 custom themes installed".to_string()
            } else {
                format!("{valid_count} valid theme(s) ({v2_count} v2)")
            },
            details: Vec::new(),
        }
    }
}

pub(crate) fn check_characters(chars_dir: &Path) -> DiagnosticCheck {
    if !chars_dir.is_dir() {
        return DiagnosticCheck {
            id: "characters",
            label: "Claw Characters",
            level: CheckLevel::Ok,
            summary: "Bundled defaults will be extracted on first session".to_string(),
            details: Vec::new(),
        };
    }

    let mut valid_count = 0usize;
    let mut v2_count = 0usize;
    let mut portrait_count = 0usize;
    let mut warnings = Vec::new();
    let mut errors = Vec::new();

    if let Ok(entries) = std::fs::read_dir(chars_dir) {
        for entry in entries.flatten() {
            let dir = entry.path();
            if !dir.is_dir() {
                continue;
            }
            if !dir.join("CHARACTER.toml").exists() && !dir.join("manifest.toml").exists() {
                continue;
            }
            let diag = validate_character_package_dir(&dir);
            warnings.extend(diag.warnings);
            if let Some(err) = diag.error {
                errors.push(err);
            } else {
                valid_count += 1;
                if diag.schema_version >= 2 {
                    v2_count += 1;
                }
                if diag.has_portrait {
                    portrait_count += 1;
                }
            }
        }
    }

    if !errors.is_empty() {
        let mut details = errors;
        details.extend(warnings);
        DiagnosticCheck {
            id: "characters",
            label: "Claw Characters",
            level: CheckLevel::Fail,
            summary: format!(
                "{} broken character package(s), {valid_count} valid",
                details.len()
            ),
            details,
        }
    } else if !warnings.is_empty() {
        DiagnosticCheck {
            id: "characters",
            label: "Claw Characters",
            level: CheckLevel::Warn,
            summary: format!(
                "{valid_count} valid character(s) ({v2_count} v2, {portrait_count} portrait) with {} warning(s)",
                warnings.len()
            ),
            details: warnings,
        }
    } else {
        DiagnosticCheck {
            id: "characters",
            label: "Claw Characters",
            level: CheckLevel::Ok,
            summary: format!(
                "{valid_count} valid character(s) ({v2_count} v2, {portrait_count} portrait)"
            ),
            details: Vec::new(),
        }
    }
}

pub(crate) fn check_skills(skills_dir: &Path) -> DiagnosticCheck {
    if !skills_dir.is_dir() {
        return DiagnosticCheck {
            id: "skills",
            label: "Claw Skills",
            level: CheckLevel::Ok,
            summary: "Bundled skills will be seeded on first launch".to_string(),
            details: Vec::new(),
        };
    }

    let diagnostics = diagnose_skills_dir(skills_dir);
    let mut v2_count = 0usize;
    let mut bundled_count = 0usize;
    let mut local_v1_count = 0usize;
    let mut warnings = Vec::new();
    let mut errors = Vec::new();

    for diag in diagnostics {
        warnings.extend(diag.warnings);
        if let Some(err) = diag.error {
            errors.push(err);
        } else if diag.source == SkillSource::Bundled {
            bundled_count += 1;
        } else if diag.schema_version >= 2 {
            v2_count += 1;
        } else {
            local_v1_count += 1;
        }
    }

    let valid_count = v2_count + bundled_count + local_v1_count;
    let breakdown = format!("{v2_count} v2, {bundled_count} bundled, {local_v1_count} local");

    if !errors.is_empty() {
        let error_count = errors.len();
        let mut details = errors;
        details.extend(warnings);
        DiagnosticCheck {
            id: "skills",
            label: "Claw Skills",
            level: CheckLevel::Fail,
            summary: format!("{error_count} invalid skill(s), {valid_count} valid ({breakdown})"),
            details,
        }
    } else if !warnings.is_empty() {
        DiagnosticCheck {
            id: "skills",
            label: "Claw Skills",
            level: CheckLevel::Warn,
            summary: format!(
                "{valid_count} valid skill(s) ({breakdown}) with {} warning(s)",
                warnings.len()
            ),
            details: warnings,
        }
    } else {
        DiagnosticCheck {
            id: "skills",
            label: "Claw Skills",
            level: CheckLevel::Ok,
            summary: if valid_count == 0 {
                "0 skills installed".to_string()
            } else {
                format!("{valid_count} valid skill(s) ({breakdown})")
            },
            details: Vec::new(),
        }
    }
}

pub(crate) fn check_mcp_servers(servers: &[McpServerConfig]) -> DiagnosticCheck {
    if servers.is_empty() {
        return DiagnosticCheck {
            id: "mcp",
            label: "MCP Servers",
            level: CheckLevel::Ok,
            summary: "None configured".to_string(),
            details: Vec::new(),
        };
    }

    let enabled_count = servers.iter().filter(|s| s.enabled).count();
    let disabled_count = servers.len() - enabled_count;
    let mut details = Vec::new();
    let mut has_error = false;
    let mut has_warning = false;

    for srv in servers {
        let name = if srv.name.trim().is_empty() {
            "<unnamed>"
        } else {
            srv.name.trim()
        };
        let state_tag = if srv.enabled { "enabled" } else { "disabled" };

        if srv.name.trim().is_empty() {
            has_error = true;
            details.push("MCP entry has an empty server name.".to_string());
        }

        match &srv.transport {
            McpTransport::Stdio { command, args, .. } => {
                let cmd_trimmed = command.trim();
                if cmd_trimmed.is_empty() {
                    if srv.enabled {
                        has_error = true;
                    } else {
                        has_warning = true;
                    }
                    details.push(format!("[{state_tag}] '{name}' (stdio): command is empty"));
                } else if resolve_executable_in_path(cmd_trimmed).is_none() {
                    if srv.enabled {
                        has_error = true;
                    } else {
                        has_warning = true;
                    }
                    details.push(format!(
                        "[{state_tag}] '{name}' (stdio): executable '{cmd_trimmed}' not found in PATH"
                    ));
                } else {
                    details.push(format!(
                        "[{state_tag}] '{name}' (stdio): {} ({} arg(s))",
                        cmd_trimmed,
                        args.len()
                    ));
                }
            }
            McpTransport::Http {
                url, streamable, ..
            } => {
                let mode = if *streamable {
                    "streamable-http"
                } else {
                    "http"
                };
                let trimmed = url.trim();
                match reqwest::Url::parse(trimmed) {
                    Ok(parsed)
                        if (parsed.scheme() == "http" || parsed.scheme() == "https")
                            && parsed.host_str().is_some() =>
                    {
                        details.push(format!(
                            "[{state_tag}] '{name}' ({mode}): {}://{}",
                            parsed.scheme(),
                            parsed.host_str().unwrap_or_default()
                        ));
                    }
                    _ => {
                        if srv.enabled {
                            has_error = true;
                        } else {
                            has_warning = true;
                        }
                        details.push(format!(
                            "[{state_tag}] '{name}' ({mode}): invalid HTTP(S) URL '{trimmed}'"
                        ));
                    }
                }
            }
        }
    }

    let level = if has_error {
        CheckLevel::Fail
    } else if has_warning {
        CheckLevel::Warn
    } else {
        CheckLevel::Ok
    };

    DiagnosticCheck {
        id: "mcp",
        label: "MCP Servers",
        level,
        summary: format!(
            "{} configured ({enabled_count} enabled, {disabled_count} disabled)",
            servers.len()
        ),
        details,
    }
}

fn check_models(settings: &Settings) -> DiagnosticCheck {
    let claw_state = settings.resolve_model_state(&settings.claw_model);
    let mem_state = settings.resolve_model_state(&settings.memory_model);

    let describe = |slot: &str, state: &ModelConfigState| -> (CheckLevel, String) {
        match state {
            ModelConfigState::Ready(mp) => (
                CheckLevel::Ok,
                format!("{slot}: Ready ({})", mp.format_label()),
            ),
            ModelConfigState::Unconfigured => (CheckLevel::Ok, format!("{slot}: Not configured")),
            ModelConfigState::MissingApiKey { provider_name } => (
                CheckLevel::Warn,
                if matches!(provider_name.as_str(), "ChatGPT" | "GitHub Copilot") {
                    format!("{slot}: {provider_name} selected, but not signed in")
                } else {
                    format!("{slot}: {provider_name} selected, but API key is missing")
                },
            ),
            ModelConfigState::ProviderUnavailable { provider_name } => (
                CheckLevel::Warn,
                format!("{slot}: {provider_name} endpoint was removed or disabled"),
            ),
            ModelConfigState::OllamaOffline => (
                CheckLevel::Warn,
                format!("{slot}: Ollama selected, service currently offline"),
            ),
            ModelConfigState::LlamaCppOffline => (
                CheckLevel::Warn,
                format!("{slot}: llama.cpp selected, llama-server currently offline"),
            ),
        }
    };

    let (mut claw_lvl, mut claw_msg) = describe("Default", &claw_state);
    if matches!(claw_state, ModelConfigState::Unconfigured) && !settings.character_models.is_empty()
    {
        claw_lvl = CheckLevel::Warn;
        claw_msg = "Default: Missing (required even when character overrides are set)".to_string();
    }
    let (mem_lvl, mem_msg) = match mem_state {
        ModelConfigState::Unconfigured => (CheckLevel::Ok, "Dreams: Inherits Default".to_string()),
        ref other => describe("Dreams", other),
    };

    let mut details = Vec::new();
    let mut override_warn = false;
    let mut sorted_overrides: Vec<_> = settings.character_models.iter().collect();
    sorted_overrides.sort_by_key(|(id, _)| *id);
    for (char_id, mp) in sorted_overrides {
        let st = settings.resolve_model_state(&Some(mp.clone()));
        let (lvl, msg) = describe(&format!("Character ({char_id})"), &st);
        if lvl == CheckLevel::Warn {
            override_warn = true;
        }
        details.push(msg);
    }

    let level = if claw_lvl == CheckLevel::Warn || mem_lvl == CheckLevel::Warn || override_warn {
        CheckLevel::Warn
    } else {
        CheckLevel::Ok
    };

    let overrides_note = if settings.character_models.is_empty() {
        String::new()
    } else {
        format!(
            "; {} character override(s)",
            settings.character_models.len()
        )
    };

    DiagnosticCheck {
        id: "models",
        label: "AI Models",
        level,
        summary: format!("{claw_msg}; {mem_msg}{overrides_note}"),
        details,
    }
}

fn check_shell_integration() -> DiagnosticCheck {
    let shell_raw = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_string());
    let shell_name = Path::new(&shell_raw)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("unknown");
    let supported = matches!(shell_name, "bash" | "zsh" | "fish" | "nu");
    let enabled = boxxy_sys_utils::env::shell_integration_enabled();

    if !enabled {
        DiagnosticCheck {
            id: "shell",
            label: "Shell Integration",
            level: CheckLevel::Ok,
            summary: format!("Opted out via BOXXY_SHELL_INTEGRATION=0 (SHELL={shell_raw})"),
            details: Vec::new(),
        }
    } else if supported {
        DiagnosticCheck {
            id: "shell",
            label: "Shell Integration",
            level: CheckLevel::Ok,
            summary: format!("Enabled for '{shell_name}' ({shell_raw})"),
            details: Vec::new(),
        }
    } else {
        DiagnosticCheck {
            id: "shell",
            label: "Shell Integration",
            level: CheckLevel::Warn,
            summary: format!(
                "SHELL='{shell_raw}' does not have built-in OSC 133 auto-shims (supported: bash, zsh, fish, nu)"
            ),
            details: Vec::new(),
        }
    }
}

fn check_agent_daemon(ctx: &ActionContext, expected_config_dir: &Path) -> DiagnosticCheck {
    let bus_name = boxxy_sys_utils::agent_bus_name();
    match ctx.run_async(cli_ops::query_status()) {
        Ok(status) => {
            let expected_ver = full_version_str();
            let mut details = vec![format!(
                "Power: {}, Dream Cycle: {}, Active Claw Panes: {}, Detached Shells: {}",
                status.power_source,
                status.dream_cycle,
                status.active_claw_panes,
                status.detached_shells
            )];
            if let Some(ref fp) = status.daemon_footprint {
                details.push(format!("Daemon Footprint: {}", fp.format_human()));
            }
            if let Some(ref ui_fp) = status.ui_footprint {
                details.push(format!("UI Footprint: {}", ui_fp.format_human()));
            }

            let mut level = CheckLevel::Ok;
            if status.version != expected_ver {
                level = CheckLevel::Warn;
                details.push(format!(
                    "Version mismatch: daemon is '{}', CLI is '{expected_ver}' (will auto-upgrade on next window launch or `+agent restart`).",
                    status.version
                ));
            }
            if Path::new(&status.config_dir) != expected_config_dir {
                level = CheckLevel::Warn;
                details.push(format!(
                    "Config dir mismatch: daemon uses '{}', expected '{}'.",
                    status.config_dir,
                    expected_config_dir.display()
                ));
            }

            DiagnosticCheck {
                id: "daemon",
                label: "Host Daemon",
                level,
                summary: format!("Running v{} on {bus_name}", status.version),
                details,
            }
        }
        Err(_) => {
            let expected_bin = expected_agent_binary_path();
            if let Some(ref bin_path) = expected_bin
                && bin_path.is_file()
            {
                DiagnosticCheck {
                    id: "daemon",
                    label: "Host Daemon",
                    level: CheckLevel::Ok,
                    summary: format!(
                        "Idle / not running on {bus_name} (binary ready at {})",
                        bin_path.display()
                    ),
                    details: Vec::new(),
                }
            } else if boxxy_sys_utils::is_flatpak() {
                DiagnosticCheck {
                    id: "daemon",
                    label: "Host Daemon",
                    level: CheckLevel::Ok,
                    summary: format!(
                        "Not yet deployed on host ({bus_name}; deployed automatically on first window launch)"
                    ),
                    details: Vec::new(),
                }
            } else {
                DiagnosticCheck {
                    id: "daemon",
                    label: "Host Daemon",
                    level: CheckLevel::Warn,
                    summary: format!(
                        "Not running on {bus_name} and sibling `boxxy-agent` binary was not found alongside current executable"
                    ),
                    details: Vec::new(),
                }
            }
        }
    }
}

fn expected_agent_binary_path() -> Option<PathBuf> {
    if boxxy_sys_utils::is_flatpak() {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .map(|h| h.join(".local/boxxy-terminal/boxxy-agent"))
    } else {
        let mut p = std::env::current_exe().ok()?;
        p.pop();
        p.push("boxxy-agent");
        Some(p)
    }
}

fn resolve_executable_in_path(cmd: &str) -> Option<PathBuf> {
    let candidate = Path::new(cmd);
    if candidate.components().count() > 1 {
        return is_executable_file(candidate).then(|| candidate.to_path_buf());
    }
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let full = dir.join(cmd);
        if is_executable_file(&full) {
            return Some(full);
        }
    }
    None
}

fn is_executable_file(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path)
            .map(|m| m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn apply_local_env_keys(settings: &mut Settings) {
    for &(env_var, provider) in PROVIDER_ENV_KEY_MAP {
        if let Ok(val) = std::env::var(env_var)
            && !val.trim().is_empty()
        {
            settings
                .api_keys
                .insert(provider.to_string(), val.trim().to_string());
        }
    }
}

fn render_human_report(ctx: &ActionContext, report: &DoctorReport) {
    println!(
        "{} {}  {}",
        ctx.style.bold("Boxxy Doctor"),
        ctx.style.dim(&format!("({})", report.version)),
        ctx.style
            .cyan(&format!("[instance: {}]", report.instance_mode))
    );
    println!(
        "  {} {}   {} {}",
        ctx.style.dim("GTK App ID:"),
        report.app_id,
        ctx.style.dim("D-Bus:"),
        report.agent_bus_name
    );
    println!();

    for check in &report.checks {
        let badge = match check.level {
            CheckLevel::Ok => ctx.style.green("[OK]  "),
            CheckLevel::Warn => ctx.style.yellow("[WARN]"),
            CheckLevel::Fail => ctx.style.red("[FAIL]"),
        };
        println!(
            "  {} {:<19} {}",
            badge,
            ctx.style.bold(check.label),
            check.summary
        );
        for detail in &check.details {
            println!("         {}", ctx.style.dim(&format!("• {detail}")));
        }
    }

    println!();
    if report.ok {
        println!("{}", ctx.style.green("All critical checks passed."));
    } else {
        println!(
            "{}",
            ctx.style
                .red("One or more checks failed. Fix the reported issues above.")
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn check_community_themes_validates_v2_warns_on_legacy_v1_and_fails_on_broken() {
        let tmp = tempfile::tempdir().unwrap();
        let themes_dir = tmp.path().join("themes");
        fs::create_dir_all(&themes_dir).unwrap();

        // 1. Empty directory -> Ok
        let empty = check_community_themes(&themes_dir);
        assert_eq!(empty.level, CheckLevel::Ok);
        assert_eq!(empty.summary, "0 custom themes installed");

        // 2. Clean Themes v2 package -> Ok
        let v2_dir = themes_dir.join("slate-ocean");
        fs::create_dir_all(&v2_dir).unwrap();
        fs::write(
            v2_dir.join("manifest.toml"),
            "schema_version = 2\n[package]\nversion = \"1.0.0\"\nauthors = [\"tester\"]\ndescription = \"Synthetic slate theme.\"\nlicense = \"MIT\"\ntags = [\"dark\"]\n",
        )
        .unwrap();
        fs::write(
            v2_dir.join("THEME.toml"),
            "id = \"e9b5c624-1f8d-4a37-b54c-3c4d5e6f7a03\"\nname = \"Slate Ocean\"\nmode = \"dark\"\n[colors]\nwindow_bg = \"#1c2026\"\nwindow_fg = \"#eef2f6\"\naccent = \"#3daee9\"\nsecondary = \"#9b59b6\"\nhighlight = \"#fdbc4b\"\n",
        )
        .unwrap();

        let v2_only = check_community_themes(&themes_dir);
        assert_eq!(
            v2_only.level,
            CheckLevel::Ok,
            "details: {:?}",
            v2_only.details
        );
        assert_eq!(v2_only.summary, "1 valid theme(s) (1 v2)");

        // 3. Adding a legacy flat `.toml` theme emits a migration Warn
        fs::write(
            themes_dir.join("legacy-mint.toml"),
            "[meta]\nname = \"Legacy Mint\"\nmode = \"light\"\n[colors]\nwindow_bg = \"#f0faf4\"\nwindow_fg = \"#111418\"\naccent = \"#2ec27e\"\nsecondary = \"#6baed6\"\nhighlight = \"#f4a261\"\n",
        )
        .unwrap();

        let with_legacy = check_community_themes(&themes_dir);
        assert_eq!(with_legacy.level, CheckLevel::Warn);
        assert!(
            with_legacy
                .summary
                .contains("2 valid theme(s) (1 v2, 1 legacy v1)")
        );
        assert!(with_legacy.details[0].contains("legacy v1"));

        // 4. Adding a malformed theme reports Fail
        fs::write(
            themes_dir.join("broken.toml"),
            "[colors]\nwindow_bg = \"not-hex\"\n",
        )
        .unwrap();
        let with_broken = check_community_themes(&themes_dir);
        assert_eq!(with_broken.level, CheckLevel::Fail);
        assert!(with_broken.summary.contains("1 invalid theme(s)"));
    }

    #[test]
    fn check_skills_validates_v2_bundled_local_shadowed_and_broken() {
        let tmp = tempfile::tempdir().unwrap();
        let skills_dir = tmp.path().join("skills");
        fs::create_dir_all(&skills_dir).unwrap();

        // 1. Empty directory -> Ok
        let empty = check_skills(&skills_dir);
        assert_eq!(empty.level, CheckLevel::Ok);
        assert_eq!(empty.summary, "0 skills installed");

        // 2. Clean Skills v2 package + bundled default skill -> Ok
        let v2_dir = skills_dir.join("git-commit-coach");
        fs::create_dir_all(&v2_dir).unwrap();
        fs::write(
            v2_dir.join("manifest.toml"),
            "schema_version = 2\n[package]\nid = \"550e8400-e29b-41d4-a716-446655440000\"\nversion = \"1.0.0\"\nauthors = [\"tester\"]\ndescription = \"Synthetic commit review skill.\"\nlicense = \"MIT\"\ncategory = \"development\"\ntags = [\"git\"]\n",
        )
        .unwrap();
        fs::write(
            v2_dir.join("SKILL.md"),
            "---\nname: Git Commit Coach\ndescription: Guides conventional commits.\ntriggers:\n  - git commit\n---\n# Instructions\nInspect staged hunks carefully before proposing a commit title.\n",
        )
        .unwrap();

        let bundled_dir = skills_dir.join("boxxy-theme-creator");
        fs::create_dir_all(&bundled_dir).unwrap();
        fs::write(
            bundled_dir.join("SKILL.md"),
            "---\nname: Boxxy Theme Creator\ndescription: Author Themes v2 packages.\n---\n# Theme Creator\n",
        )
        .unwrap();

        let clean = check_skills(&skills_dir);
        assert_eq!(clean.level, CheckLevel::Ok, "details: {:?}", clean.details);
        assert_eq!(clean.summary, "2 valid skill(s) (1 v2, 1 bundled, 0 local)");

        // 3. Shadowed flat `<slug>.md` file -> Warn
        fs::write(
            skills_dir.join("git-commit-coach.md"),
            "---\nname: Legacy Coach\ndescription: Old\n---\n# Old\n",
        )
        .unwrap();
        let with_shadowed = check_skills(&skills_dir);
        assert_eq!(with_shadowed.level, CheckLevel::Warn);
        assert!(with_shadowed.details[0].contains("shadowed by folder skill"));

        // 4. Broken v2 manifest -> Fail
        let broken_dir = skills_dir.join("broken-skill");
        fs::create_dir_all(&broken_dir).unwrap();
        fs::write(broken_dir.join("manifest.toml"), "schema_version = 2\n").unwrap();
        fs::write(broken_dir.join("SKILL.md"), "# Missing frontmatter\n").unwrap();
        let with_broken = check_skills(&skills_dir);
        assert_eq!(with_broken.level, CheckLevel::Fail);
        assert!(with_broken.summary.contains("1 invalid skill(s)"));
    }
}
