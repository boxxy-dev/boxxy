use crate::actions::ActionContext;
use crate::output::OutputFormat;
use anyhow::Result;
use boxxy_shaders::{
    ShaderOrigin, ShaderSummary, discover_shader_catalog, summarize_shader_path,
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
    /// Validate `.glsl` metadata, `// control` annotations, and Naga GLSL 330 / GLES 300 compilation.
    Lint {
        /// Optional path to a specific `.glsl` file (validates the entire catalog if omitted).
        #[arg(value_name = "FILE")]
        path: Option<PathBuf>,
        /// Output machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
}

pub fn run(ctx: &ActionContext, args: &ShaderArgs) -> Result<ExitCode> {
    ctx.apply_dev_overrides();
    let cmd = args
        .command
        .clone()
        .unwrap_or(ShaderSubcommand::List { json: false });

    match cmd {
        ShaderSubcommand::List { json } => run_list(ctx, json),
        ShaderSubcommand::Lint { path, json } => run_lint(ctx, path.as_deref(), json),
    }
}

fn run_list(ctx: &ActionContext, json: bool) -> Result<ExitCode> {
    let items = discover_shader_catalog();
    if ctx.format(json) == OutputFormat::Json {
        println!("{}", serde_json::to_string_pretty(&items)?);
        return Ok(ExitCode::SUCCESS);
    }

    println!("{}", ctx.style.bold("Available Terminal Shaders:"));
    for s in &items {
        let origin_tag = match s.origin {
            ShaderOrigin::Bundled => ctx.style.cyan("[bundled]"),
            ShaderOrigin::UserFile(_) => ctx.style.yellow("[custom] "),
        };
        let status = if s.valid {
            ctx.style.green("ok")
        } else {
            ctx.style.red("error")
        };
        println!(
            "  {} {:<28} {:<14} {:<20} ({status})",
            origin_tag,
            s.id,
            format!("{}", s.category),
            format!("{}", s.animation),
        );
    }
    Ok(ExitCode::SUCCESS)
}

fn run_lint(ctx: &ActionContext, target: Option<&std::path::Path>, json: bool) -> Result<ExitCode> {
    let items: Vec<ShaderSummary> = if let Some(path) = target {
        vec![summarize_shader_path(path)]
    } else {
        discover_shader_catalog()
    };

    let any_invalid = items.iter().any(|s| !s.valid);
    if ctx.format(json) == OutputFormat::Json {
        println!("{}", serde_json::to_string_pretty(&items)?);
        return Ok(if any_invalid {
            ExitCode::FAILURE
        } else {
            ExitCode::SUCCESS
        });
    }

    for item in &items {
        if item.valid {
            println!(
                "{} {} — {} · {} ({} controls)",
                ctx.style.green("PASS"),
                ctx.style.bold(&item.id),
                item.default_mode,
                item.animation,
                item.controls.len()
            );
            for diag in &item.diagnostics {
                println!("      hint: {diag}");
            }
        } else {
            println!("{} {}", ctx.style.red("FAIL"), ctx.style.bold(&item.id));
            for diag in &item.diagnostics {
                println!("      {}", ctx.style.red(&diag.to_string()));
            }
        }
    }

    Ok(if any_invalid {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}
