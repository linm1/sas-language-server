//! The `sas-language-server` executable, which speaks the Language Server Protocol, or the Model Context Protocol
//! with `--mcp`, on standard input and output.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use lsp_server::Connection;
use sas_language_server::mcp;
use sas_language_server::server::Server;

const USAGE: &str = "\
Usage: sas-language-server [--stdio]
       sas-language-server --mcp [--root <dir>]...

Runs the SAS, DS2 and CASL language server on standard input and output.

Options:
  --stdio         Speak the Language Server Protocol. This is the default.
  --mcp           Speak the Model Context Protocol and offer the features of the server as tools.
  --root <dir>    A workspace folder of the MCP server. The default is the current directory.
  --version       Print the version.
  --help          Print this text.
";

/// What the command line asks for.
enum Mode {
    Lsp,
    Mcp(Vec<PathBuf>),
    /// Print a text on standard output and exit with code 0.
    Print(String),
}

fn main() -> ExitCode {
    match parse_arguments(std::env::args_os().skip(1)) {
        Ok(Mode::Print(text)) => {
            print!("{text}");
            ExitCode::SUCCESS
        }
        Ok(Mode::Lsp) => serve_lsp(),
        Ok(Mode::Mcp(roots)) => serve_mcp(roots),
        Err(message) => {
            eprintln!("{message}\n\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

/// Reads the arguments in order. `--help` and `--version` end the reading when they are reached, and a usage error
/// before them ends it with the message of the error.
fn parse_arguments(arguments: impl Iterator<Item = OsString>) -> Result<Mode, String> {
    let mut arguments = arguments;
    let (mut stdio, mut mcp) = (false, false);
    let mut roots = Vec::new();
    while let Some(argument) = arguments.next() {
        match argument.to_string_lossy().as_ref() {
            "--version" | "-V" => {
                return Ok(Mode::Print(format!("sas-language-server {}\n", env!("CARGO_PKG_VERSION"))));
            }
            "--help" | "-h" => return Ok(Mode::Print(USAGE.to_string())),
            "--stdio" if mcp => return Err("--stdio cannot be combined with --mcp".to_string()),
            "--stdio" if !roots.is_empty() => return Err("--stdio cannot be combined with --root".to_string()),
            "--stdio" => stdio = true,
            "--mcp" if stdio => return Err("--mcp cannot be combined with --stdio".to_string()),
            "--mcp" => mcp = true,
            "--root" if stdio => return Err("--root cannot be combined with --stdio".to_string()),
            "--root" => {
                let directory = arguments.next().ok_or("--root needs a directory")?;
                roots.push(root_directory(directory)?);
            }
            other => return Err(format!("unknown argument {other}")),
        }
    }
    match (mcp, roots.is_empty()) {
        (true, _) => Ok(Mode::Mcp(roots)),
        (false, true) => Ok(Mode::Lsp),
        (false, false) => Err("--root needs --mcp".to_string()),
    }
}

/// Returns the absolute path of a `--root` directory without resolving its components, or the message of a usage
/// error when it is not an existing directory.
fn root_directory(directory: OsString) -> Result<PathBuf, String> {
    let path =
        std::path::absolute(&directory).map_err(|error| format!("--root {}: {error}", directory.to_string_lossy()))?;
    if path.is_dir() { Ok(path) } else { Err(format!("--root {}: not a directory", path.display())) }
}

/// Runs the language server until the client sends exit.
fn serve_lsp() -> ExitCode {
    let (connection, threads) = Connection::stdio();
    let result = Server::serve(&connection);
    drop(connection);
    let joined = threads.join();
    match (result, joined) {
        (Ok(()), Ok(())) => ExitCode::SUCCESS,
        (Err(error), _) => {
            eprintln!("sas-language-server: {error}");
            ExitCode::FAILURE
        }
        (_, Err(error)) => {
            eprintln!("sas-language-server: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Runs the MCP server until standard input ends. Without roots the current directory is the only root.
fn serve_mcp(roots: Vec<PathBuf>) -> ExitCode {
    let roots = if roots.is_empty() {
        match std::env::current_dir() {
            Ok(directory) => vec![directory],
            Err(error) => {
                eprintln!("sas-language-server: the current directory cannot be read: {error}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        roots
    };
    match mcp::serve(roots) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("sas-language-server: {error}");
            ExitCode::FAILURE
        }
    }
}
