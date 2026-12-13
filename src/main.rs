//! The `sas-language-server` executable, which speaks the Language Server Protocol on standard input and output.

use std::process::ExitCode;

use lsp_server::Connection;
use sas_language_server::server::Server;

const USAGE: &str = "\
Usage: sas-language-server [--stdio]

Runs the SAS, DS2 and CASL language server on standard input and output.

Options:
  --stdio      Use standard input and output. This is the only transport and the default.
  --version    Print the version.
  --help       Print this text.
";

fn main() -> ExitCode {
    for argument in std::env::args().skip(1) {
        match argument.as_str() {
            "--version" | "-V" => {
                println!("sas-language-server {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            "--help" | "-h" => {
                print!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            "--stdio" => {}
            other => {
                eprintln!("unknown argument {other}\n\n{USAGE}");
                return ExitCode::from(2);
            }
        }
    }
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
