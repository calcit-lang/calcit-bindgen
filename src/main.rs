use std::path::PathBuf;

use calcit_bindgen::{
    GenerationBackend, ImportWitOptions, ImportWitTarget, InterfaceContract,
    check_contract_directory, compare, compare_component, generate_contract_directory,
    import_wit_to_directory, load_contract,
};
use clap::{Parser, Subcommand, ValueEnum};

#[derive(Debug, Parser)]
#[command(name = "calcit-bindgen", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Validate a supported native or Component Interface IR contract.
    Validate {
        input: PathBuf,
        /// Check the binding value layouts against an external, single-world WIT package before embedding it.
        #[arg(long)]
        wit: Option<PathBuf>,
    },
    /// Compare two validated Interface IR v2/v3 contracts.
    Diff {
        old: PathBuf,
        new: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Generate deterministic managed artifacts and a versioned manifest.
    Generate {
        input: PathBuf,
        #[arg(long)]
        out: PathBuf,
        /// Core WebAssembly module implementing a Component Interface IR contract.
        #[arg(long)]
        core_module: Option<PathBuf>,
        /// Select backends; native defaults to all and Component defaults to WIT.
        #[arg(long = "backend", value_enum)]
        backends: Vec<BackendArg>,
    },
    /// Check generated artifacts without modifying the output directory.
    Check {
        input: PathBuf,
        #[arg(long)]
        out: PathBuf,
        /// Core WebAssembly module used when the Component artifacts were generated.
        #[arg(long)]
        core_module: Option<PathBuf>,
        /// Select the same backend set recorded by the generated manifest.
        #[arg(long = "backend", value_enum)]
        backends: Vec<BackendArg>,
    },
    /// Generate typed Calcit bindings directly from an external WIT package.
    ImportWit {
        /// Path to a `.wit` file or WIT package directory.
        wit_path: PathBuf,
        /// Target WIT interface `<namespace>:<package>/<interface>[@<version>]` (mutually exclusive with `--world`).
        #[arg(long, conflicts_with = "world")]
        interface: Option<String>,
        /// Target WIT world name (mutually exclusive with `--interface`).
        #[arg(long, conflicts_with = "interface")]
        world: Option<String>,
        /// Target Calcit namespace (for example `app.wit.store`).
        #[arg(long)]
        ns: String,
        /// Output directory where `bindings.cirru` will be written.
        #[arg(long)]
        out: PathBuf,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum BackendArg {
    Rust,
    Calcit,
    #[value(name = "typescript")]
    TypeScript,
    Wit,
}

impl From<BackendArg> for GenerationBackend {
    fn from(value: BackendArg) -> Self {
        match value {
            BackendArg::Rust => Self::Rust,
            BackendArg::Calcit => Self::Calcit,
            BackendArg::TypeScript => Self::TypeScript,
            BackendArg::Wit => Self::Wit,
        }
    }
}

fn main() {
    if let Err(error) = run(Cli::parse()) {
        eprintln!("calcit-bindgen failed: {error}");
        std::process::exit(1);
    }
}

fn run(cli: Cli) -> Result<(), String> {
    match cli.command {
        Command::Validate { input, wit } => {
            let contract = load_contract(input)?;
            if let Some(path) = wit {
                let InterfaceContract::Component(document) = &contract else {
                    return Err("--wit requires a Component Interface IR contract".to_owned());
                };
                calcit_bindgen::validate_external_wit(document, &path)?;
            }
            println!(
                "valid {} Interface IR v{}: {} {} ({} declarations, {} definitions)",
                contract.kind_name(),
                contract.version(),
                contract.package(),
                contract.package_version(),
                contract.declarations_len(),
                contract.definitions_len()
            );
        }
        Command::Diff { old, new, json } => {
            let old = load_contract(old)?;
            let new = load_contract(new)?;
            let report = match (old, new) {
                (InterfaceContract::Native(old), InterfaceContract::Native(new)) => {
                    compare(&old, &new)
                }
                (InterfaceContract::Component(old), InterfaceContract::Component(new)) => {
                    compare_component(&old, &new)
                }
                _ => {
                    return Err(
                        "diff requires both inputs to use the same Interface IR boundary"
                            .to_owned(),
                    );
                }
            };
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).map_err(|error| format!(
                        "failed to encode compatibility report: {error}"
                    ))?
                );
            } else if report.changes.is_empty() {
                println!("compatible: no interface changes");
            } else {
                println!("compatible: {}", report.compatible);
                for change in &report.changes {
                    println!("- {:?} {}: {}", change.kind, change.path, change.message);
                }
            }
            if !report.compatible {
                return Err("breaking Interface IR changes detected".to_owned());
            }
        }
        Command::Generate {
            input,
            out,
            core_module,
            backends,
        } => {
            let contract = load_contract(input)?;
            let backends = backends
                .into_iter()
                .map(GenerationBackend::from)
                .collect::<Vec<_>>();
            let manifest =
                generate_contract_directory(&contract, core_module.as_deref(), &out, &backends)?;
            println!(
                "generated {} artifact(s) for {} {} in {}",
                manifest.files.len(),
                manifest.package,
                manifest.package_version,
                out.display()
            );
        }
        Command::Check {
            input,
            out,
            core_module,
            backends,
        } => {
            let contract = load_contract(input)?;
            let backends = backends
                .into_iter()
                .map(GenerationBackend::from)
                .collect::<Vec<_>>();
            let report =
                check_contract_directory(&contract, core_module.as_deref(), &out, &backends)?;
            if report.current {
                println!("generated artifacts are current: {}", out.display());
            } else {
                for issue in report.issues {
                    eprintln!("[{}] {}: {}", issue.kind, issue.path, issue.message);
                }
                return Err("generated artifacts are not current".to_owned());
            }
        }
        Command::ImportWit {
            wit_path,
            interface,
            world,
            ns,
            out,
        } => {
            let target = match (interface, world) {
                (Some(iface), None) => ImportWitTarget::Interface(iface),
                (None, Some(world_name)) => ImportWitTarget::World(world_name),
                (None, None) => {
                    return Err(
                        "either --interface <ns:pkg/iface[@ver]> or --world <world> must be specified"
                            .to_owned(),
                    );
                }
                (Some(_), Some(_)) => {
                    return Err("--interface and --world are mutually exclusive".to_owned());
                }
            };
            let result = import_wit_to_directory(
                wit_path,
                &ImportWitOptions {
                    target,
                    namespace: ns,
                },
                out,
            )?;
            println!(
                "generated Calcit WIT bindings in {} ({} type(s), {} import(s))",
                result.output_path.display(),
                result.type_count,
                result.import_count
            );
        }
    }
    Ok(())
}
