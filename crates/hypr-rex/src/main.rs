mod input;
mod pane;
mod rex;
mod screen;
mod tty;

use std::process::ExitCode;

use clap::{Parser, Subcommand};

use rex::{Server, control::Block};

/// Rex blocks as Hyprland windows.
#[derive(Parser)]
#[command(version)]
struct Cli {
    /// The Rex server's endpoint: `unix:///path` or a socket path.
    #[arg(long, env = "REX_SERVER", global = true)]
    server: Option<String>,

    #[command(subcommand)]
    command: Command,
}

// TODO: daemon, ls, show, hide, toggle and menu land with milestones 2 and 3.
#[derive(Subcommand)]
enum Command {
    /// Show one terminal block in this terminal, taking ownership of it.
    Pane {
        /// Session ID, such as `session:<uuid>`.
        session: String,
        /// Block ID, such as `block:<uuid>`.
        block: String,
    },
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    let Some(server) = cli.server else {
        eprintln!("hypr-rex: no Rex server: pass --server or set REX_SERVER");
        return ExitCode::FAILURE;
    };
    let server = Server::parse(&server);

    let result = match cli.command {
        Command::Pane { session, block } => pane::run(server, Block { session, id: block }).await,
    };

    // Exit now: the runtime would otherwise wait on stdin's blocking read.
    match result {
        Ok(_) => std::process::exit(0),
        Err(err) => {
            eprintln!("hypr-rex: {err:#}");
            std::process::exit(1)
        }
    }
}
