use crate::actions::ActionContext;
use crate::output::OutputFormat;
use anyhow::Result;
use boxxy_shaders::{
    BUNDLED_PREFIX, ShaderOrigin, discover_shader_catalog, load_and_compile_shader,
    summarize_shader_path,
};
use clap::{Args, Subcommand};
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Args, Debug, Clone)]
#[command(about = "List or validate Ghostty / Shadertoy GLSL shaders")]
pub struct ShaderArgs {
    #[command(subcommand)]
    pub command: Option<ShaderSubcommand>,
}

#[derive(Subcommand, Debug, Clone)]
pub enum ShaderSubcommand {
    /// List bundled presets and custom shaders in `<config_dir>/shaders/`.
    List {
        /// Output machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Validate `.glsl` metadata, `// control` annotations, and Naga WGSL compilation.
    Lint {
        /// Optional bundled ID (`bundled:crt_classic`) or path to a `.glsl` file (validates all if omitted).
        #[arg(value_name = "TARGET")]
        path: Option<PathBuf>,
        /// Output machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
}

pub fn run(ctx: &ActionContext, args: &ShaderArgs) -> Result<ExitCode> {
    ctx.apply_dev_overrides();
    match args.command.as_ref() {
        None => run_list(ctx, false),
        Some(ShaderSubcommand::List { json }) => run_list(ctx, *json),
        Some(ShaderSubcommand::Lint { path, json }) => run_lint(ctx, path.as_deref(), *json),
    }
}

fn run_list(ctx: &ActionContext, json: bool) -> Result<ExitCode> {
    let catalog = discover_shader_catalog();
    if ctx.format(json) == OutputFormat::Json {
        let items: Vec<serde_json::Value> = catalog
            .iter()
            .map(|s| {
                serde_json::json!({
                    "id": s.id,
                    "name": s.name,
                    "origin": match s.origin {
                        ShaderOrigin::Bundled => "bundled",
                        ShaderOrigin::UserFile(_) => "user",
                    },
                    "category": format!("{:?}", s.category),
                    "mode": format!("{:?}", s.default_mode),
                    "animation": format!("{:?}", s.animation),
                    "valid": s.valid,
                    "controls": s.controls.len(),
                })
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&items)?);
        return Ok(ExitCode::SUCCESS);
    }

    println!(
        "{} ({} shaders)",
        ctx.style
            .bold("Boxxy Terminal Shaders (GLSL -> Naga -> WGSL)"),
        catalog.len()
    );
    for s in &catalog {
        let origin = match s.origin {
            ShaderOrigin::Bundled => "bundled",
            ShaderOrigin::UserFile(_) => "user",
        };
        let status = if s.valid {
            ctx.style.green("OK")
        } else {
            ctx.style.red("ERR")
        };
        println!(
            "  [{status}] {:<28} {:<18} ({origin}, {:?}, {} controls)",
            s.id,
            s.name,
            s.category,
            s.controls.len()
        );
    }
    Ok(ExitCode::SUCCESS)
}

fn run_lint(ctx: &ActionContext, target: Option<&std::path::Path>, json: bool) -> Result<ExitCode> {
    if let Some(target_path) = target {
        let raw = target_path.to_string_lossy();
        if raw.starts_with(BUNDLED_PREFIX) {
            return match load_and_compile_shader(&raw) {
                Ok(compiled) => {
                    if ctx.format(json) == OutputFormat::Json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&serde_json::json!({
                                "id": compiled.id,
                                "valid": true,
                                "wgsl_bytes": compiled.fragment_wgsl.len(),
                                "controls": compiled.controls.specs.len(),
                                "uses_previous_frame": compiled.capabilities.uses_previous_frame,
                                "animation": format!("{:?}", compiled.capabilities.effective_animation(&compiled.metadata)),
                            }))?
                        );
                    } else {
                        println!(
                            "{} {} -> WGSL ({} bytes, {} controls, animation={:?})",
                            ctx.style.green("PASS"),
                            compiled.id,
                            compiled.fragment_wgsl.len(),
                            compiled.controls.specs.len(),
                            compiled
                                .capabilities
                                .effective_animation(&compiled.metadata),
                        );
                    }
                    Ok(ExitCode::SUCCESS)
                }
                Err(err) => {
                    if ctx.format(json) == OutputFormat::Json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&serde_json::json!({
                                "id": raw,
                                "valid": false,
                                "error": err.to_string(),
                            }))?
                        );
                    } else {
                        eprintln!("{} {}: {err}", ctx.style.red("FAIL"), raw);
                    }
                    Ok(ExitCode::FAILURE)
                }
            };
        }

        let summary = summarize_shader_path(target_path);
        if ctx.format(json) == OutputFormat::Json {
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "id": summary.id,
                    "valid": summary.valid,
                    "controls": summary.controls.len(),
                    "diagnostics": summary.diagnostics.iter().map(ToString::to_string).collect::<Vec<_>>(),
                }))?
            );
        } else if summary.valid {
            println!(
                "{} {} ({} controls)",
                ctx.style.green("PASS"),
                summary.id,
                summary.controls.len()
            );
        } else {
            eprintln!("{} {}", ctx.style.red("FAIL"), summary.id);
            for d in &summary.diagnostics {
                eprintln!("  {d}");
            }
        }
        return Ok(if summary.valid {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        });
    }

    // Lint full catalog (bundled + user dir).
    let catalog = discover_shader_catalog();
    let failed = catalog.iter().filter(|s| !s.valid).count();
    if ctx.format(json) == OutputFormat::Json {
        let items: Vec<serde_json::Value> = catalog
            .iter()
            .map(|s| {
                serde_json::json!({
                    "id": s.id,
                    "valid": s.valid,
                    "diagnostics": s.diagnostics.iter().map(ToString::to_string).collect::<Vec<_>>(),
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "total": catalog.len(),
                "failed": failed,
                "shaders": items,
            }))?
        );
    } else {
        for s in &catalog {
            if s.valid {
                println!("{} {}", ctx.style.green("PASS"), s.id);
            } else {
                eprintln!("{} {}", ctx.style.red("FAIL"), s.id);
                for d in &s.diagnostics {
                    eprintln!("  {d}");
                }
            }
        }
    }
    Ok(if failed == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}
