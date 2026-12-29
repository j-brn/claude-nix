//! Restricts itself with Landlock and seccomp and then becomes the given program, so that a
//! compromised service reaches no TCP port but the ones named here.

use std::convert::Infallible;
use std::ffi::OsString;
use std::os::unix::process::CommandExt;
use std::process::{self, Command};

use clap::Parser;

mod landlock;
mod seccomp;

use self::landlock::TcpPorts;

#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
compile_error!("the seccomp filter knows only the system calls of x86_64 Linux");

/// Runs a program with TCP limited to the named ports, and without signals or abstract unix
/// sockets to the outside.
#[derive(Parser)]
struct Cli {
    #[command(flatten)]
    ports: TcpPorts,
    /// The program to run and its arguments.
    #[arg(last = true, required = true)]
    command: Vec<OsString>,
}

fn run(cli: &Cli) -> Result<Infallible, String> {
    let (program, args) = cli
        .command
        .split_first()
        .expect("clap requires at least the program");

    cli.ports.restrict()?;
    seccomp::install().map_err(|e| format!("cannot install the seccomp filter: {e}"))?;

    let error = Command::new(program).args(args).exec();

    Err(format!("cannot run {}: {error}", program.display()))
}

fn main() {
    let Err(error) = run(&Cli::parse());

    eprintln!("net-confine: {error}");
    process::exit(1);
}

#[cfg(test)]
mod tests {
    use clap::error::ErrorKind;

    use super::*;

    fn parse(args: &str) -> Result<Cli, ErrorKind> {
        let args = ["net-confine"].into_iter().chain(args.split_whitespace());

        Cli::try_parse_from(args).map_err(|e| e.kind())
    }

    #[test]
    fn passes_everything_after_the_separator_on() {
        let cli = parse("--connect 443 --connect 53 -- prog --bind 0 --").unwrap();

        assert_eq!(cli.command, ["prog", "--bind", "0", "--"]);
        assert_eq!(cli.ports.connect.len(), 2);
        assert!(cli.ports.bind.is_empty());
    }

    #[test]
    fn refuses_wrong_arguments() {
        for (args, expected) in [
            ("--bind 0 -- prog", ErrorKind::ValueValidation),
            ("--connect 0 -- prog", ErrorKind::ValueValidation),
            ("--connect 65536 -- prog", ErrorKind::ValueValidation),
            ("--connect 443", ErrorKind::MissingRequiredArgument),
            ("--connect 443 --", ErrorKind::MissingRequiredArgument),
            ("--listen 443 -- prog", ErrorKind::UnknownArgument),
            ("prog", ErrorKind::UnknownArgument),
        ] {
            assert_eq!(parse(args).err(), Some(expected), "{args}");
        }
    }
}
