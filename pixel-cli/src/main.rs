mod dsl;

use clap::{Parser, Subcommand};
use pixel_ops::{ExecResponse, OperationBatch, Size};
use pixel_project::{
    ImportFit, ImportImageOptions, ImportResample, ProjectError, exec_batch, failure_response,
    history, import_image_to_project, init_project, inspect_project, load_document, redo, undo,
};
use pixel_render::{render_ansi_preview, render_to_png};
use schemars::schema_for;
use std::fs;
use std::io::{self, Read};
use std::path::PathBuf;

#[derive(Debug, Parser)]
#[command(name = "pixel")]
#[command(about = "CLI-native pixel art editor for deterministic scripting workflows")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    Init {
        project: PathBuf,
        #[arg(long, value_parser = parse_size)]
        size: Size,
        #[arg(long)]
        json: bool,
    },
    Import {
        input: PathBuf,
        #[arg(long)]
        project: PathBuf,
        #[arg(long, value_parser = parse_size)]
        size: Option<Size>,
        #[arg(long, value_enum, default_value_t = ImportFitArg::Contain)]
        fit: ImportFitArg,
        #[arg(long, value_enum, default_value_t = ImportResampleArg::Triangle)]
        resample: ImportResampleArg,
        #[arg(long)]
        layer_name: Option<String>,
        #[arg(long)]
        json: bool,
    },
    Inspect {
        project: PathBuf,
        #[arg(long)]
        json: bool,
    },
    Exec {
        project: PathBuf,
        #[arg(long)]
        ops: Option<PathBuf>,
        #[arg(long)]
        stdin_json: bool,
        #[arg(long)]
        dsl: Option<String>,
        #[arg(long)]
        dry_run: bool,
    },
    Render {
        project: PathBuf,
        #[arg(long)]
        output: PathBuf,
        #[arg(long, default_value_t = 1)]
        scale: u32,
    },
    Preview {
        project: PathBuf,
        #[arg(long, default_value_t = true)]
        ansi: bool,
    },
    History {
        project: PathBuf,
        #[arg(long)]
        json: bool,
    },
    Undo {
        project: PathBuf,
        #[arg(long, default_value_t = 1)]
        steps: u64,
    },
    Redo {
        project: PathBuf,
        #[arg(long, default_value_t = 1)]
        steps: u64,
    },
    Schema {
        target: SchemaTarget,
    },
}

#[derive(Debug, Clone, clap::ValueEnum)]
enum SchemaTarget {
    Ops,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum ImportFitArg {
    Stretch,
    Contain,
    Cover,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum ImportResampleArg {
    Nearest,
    Triangle,
    Catmullrom,
    Gaussian,
    Lanczos3,
}

fn main() {
    let cli = Cli::parse();
    let exit_code = match run(cli) {
        Ok(code) => code,
        Err(error) => {
            let response = failure_response(&error);
            eprintln!(
                "{}",
                serde_json::to_string_pretty(&response).unwrap_or_else(|_| {
                    format!(
                        "{{\"ok\":false,\"error\":{{\"code\":\"{}\",\"message\":\"{}\"}}}}",
                        error.code(),
                        error.message()
                    )
                })
            );
            1
        }
    };
    std::process::exit(exit_code);
}

fn run(cli: Cli) -> Result<i32, ProjectError> {
    match cli.command {
        Command::Init {
            project,
            size,
            json,
        } => {
            let manifest = init_project(&project, size)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&manifest)?);
            } else {
                println!(
                    "initialized {} ({}x{})",
                    project.display(),
                    manifest.width,
                    manifest.height
                );
            }
            Ok(0)
        }
        Command::Import {
            input,
            project,
            size,
            fit,
            resample,
            layer_name,
            json,
        } => {
            let manifest = import_image_to_project(
                &project,
                &input,
                &ImportImageOptions {
                    canvas_size: size,
                    fit: fit.into(),
                    resample: resample.into(),
                    layer_name,
                },
            )?;
            if json {
                println!("{}", serde_json::to_string_pretty(&manifest)?);
            } else {
                println!(
                    "imported {} -> {} ({}x{})",
                    input.display(),
                    project.display(),
                    manifest.width,
                    manifest.height
                );
            }
            Ok(0)
        }
        Command::Inspect { project, json } => {
            let output = inspect_project(&project)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&output)?);
            } else {
                println!(
                    "{} {}x{} rev {}/{}",
                    output.project_id,
                    output.width,
                    output.height,
                    output.current_revision,
                    output.max_revision
                );
            }
            Ok(0)
        }
        Command::Exec {
            project,
            ops,
            stdin_json,
            dsl,
            dry_run,
        } => {
            let mut batch = load_batch(ops, stdin_json, dsl)?;
            if dry_run {
                batch.options.dry_run = true;
            }
            let response = exec_batch(&project, &batch)?;
            println!("{}", serde_json::to_string_pretty(&response)?);
            Ok(if response.ok { 0 } else { 1 })
        }
        Command::Render {
            project,
            output,
            scale,
        } => {
            let document = load_document(&project)?;
            render_to_png(&document, &output, scale).map_err(ProjectError::from)?;
            println!("{}", output.display());
            Ok(0)
        }
        Command::Preview { project, ansi } => {
            let document = load_document(&project)?;
            if ansi {
                print!("{}", render_ansi_preview(&document));
            }
            Ok(0)
        }
        Command::History { project, json } => {
            let output = history(&project)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&output)?);
            } else {
                println!("rev {}/{}", output.current_revision, output.max_revision);
                for entry in output.entries {
                    println!("{} {}", entry.revision, entry.batch.ops.len());
                }
            }
            Ok(0)
        }
        Command::Undo { project, steps } => {
            let response = undo(&project, steps)?;
            print_exec_response(response)?;
            Ok(0)
        }
        Command::Redo { project, steps } => {
            let response = redo(&project, steps)?;
            print_exec_response(response)?;
            Ok(0)
        }
        Command::Schema { target } => {
            match target {
                SchemaTarget::Ops => {
                    let schema = schema_for!(OperationBatch);
                    println!("{}", serde_json::to_string_pretty(&schema)?);
                }
            }
            Ok(0)
        }
    }
}

fn print_exec_response(response: ExecResponse) -> Result<(), ProjectError> {
    println!("{}", serde_json::to_string_pretty(&response)?);
    Ok(())
}

fn load_batch(
    ops: Option<PathBuf>,
    stdin_json: bool,
    dsl: Option<String>,
) -> Result<OperationBatch, ProjectError> {
    let input_count = ops.is_some() as u8 + stdin_json as u8 + dsl.is_some() as u8;
    if input_count != 1 {
        return Err(ProjectError::structured(
            "invalid_exec_input",
            "choose exactly one of --ops, --stdin-json, or --dsl",
        ));
    }

    if let Some(path) = ops {
        let text = fs::read_to_string(path)?;
        Ok(serde_json::from_str(&text)?)
    } else if stdin_json {
        let mut buffer = String::new();
        io::stdin().read_to_string(&mut buffer)?;
        Ok(serde_json::from_str(&buffer)?)
    } else if let Some(value) = dsl {
        let text = if value == "-" {
            let mut buffer = String::new();
            io::stdin().read_to_string(&mut buffer)?;
            buffer
        } else {
            fs::read_to_string(value)?
        };
        dsl::parse_dsl(&text)
            .map_err(|message| ProjectError::structured("dsl_parse_error", message))
    } else {
        unreachable!()
    }
}

fn parse_size(value: &str) -> Result<Size, String> {
    let Some((width, height)) = value.split_once('x') else {
        return Err("size must use WIDTHxHEIGHT".to_owned());
    };
    let width = width
        .parse::<u32>()
        .map_err(|_| format!("invalid width in size: {value}"))?;
    let height = height
        .parse::<u32>()
        .map_err(|_| format!("invalid height in size: {value}"))?;
    Ok(Size { width, height })
}

impl From<ImportFitArg> for ImportFit {
    fn from(value: ImportFitArg) -> Self {
        match value {
            ImportFitArg::Stretch => ImportFit::Stretch,
            ImportFitArg::Contain => ImportFit::Contain,
            ImportFitArg::Cover => ImportFit::Cover,
        }
    }
}

impl From<ImportResampleArg> for ImportResample {
    fn from(value: ImportResampleArg) -> Self {
        match value {
            ImportResampleArg::Nearest => ImportResample::Nearest,
            ImportResampleArg::Triangle => ImportResample::Triangle,
            ImportResampleArg::Catmullrom => ImportResample::CatmullRom,
            ImportResampleArg::Gaussian => ImportResample::Gaussian,
            ImportResampleArg::Lanczos3 => ImportResample::Lanczos3,
        }
    }
}
