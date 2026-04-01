mod commands;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "booldock", about = "A minimal Docker-like container runtime")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Create and run a new container
    Run {
        /// Path to the rootfs directory
        rootfs: String,
        /// Command to execute inside the container
        command: Vec<String>,
        /// Memory limit (e.g., 100m, 1g)
        #[arg(long)]
        memory: Option<String>,
        /// CPU limit as a fraction (e.g., 0.5 = half a core)
        #[arg(long)]
        cpus: Option<String>,
        /// Hostname for the container
        #[arg(long, default_value = "booldock")]
        hostname: String,
    },
    /// List containers
    Ps,
    /// Stop a running container
    Stop {
        /// Container ID (or prefix)
        id: String,
    },
    /// Remove a stopped container
    Rm {
        /// Container ID (or prefix)
        id: String,
    },
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::from_default_env()
                .add_directive(tracing::Level::INFO.into()),
        )
        .init();

    let cli = Cli::parse();

    let result = match cli.command {
        Commands::Run {
            rootfs,
            command,
            memory,
            cpus,
            hostname,
        } => commands::run::execute(rootfs, command, memory, cpus, hostname),
        Commands::Ps => commands::ps::execute(),
        Commands::Stop { id } => commands::stop::execute(&id),
        Commands::Rm { id } => commands::rm::execute(&id),
    };

    if let Err(e) = result {
        eprintln!("Error: {e}");
        std::process::exit(1);
    }
}
