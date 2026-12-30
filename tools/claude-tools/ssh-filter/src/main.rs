//! The SSH agent filter between a Claude jail and the host's agent, with the read relay for git
//! over SSH. `ssh-filter prompt <socket>` is the program a tmux prompt session runs.

mod agent;
mod filter;
#[cfg_attr(not(test), expect(dead_code, reason = "the relay does not use it yet"))]
mod grant;
mod peer;
#[expect(dead_code, reason = "the relay does not use it yet")]
mod push;
mod relay;
mod unlock;
mod unlocking;

use std::ffi::OsString;
use std::io::{self, Read};
use std::num::NonZeroU32;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;
use std::{env, fs, process};

use clap::ValueEnum;
use clap::builder::{PathBufValueParser, TypedValueParser};
use host_prompt::{Prompt, Silence};
use host_service::absolute;

use filter::{Filter, known_hosts};
use relay::Relay;
use unlock::Screen;

const MAX_CONNECTIONS: usize = 64;

fn serve(
    filter: &'static Filter,
    listen: &Path,
    relay: Option<(&'static Relay, &Path)>,
) -> io::Result<()> {
    let (listener, mut wake) = host_service::listen(listen)?;

    if let Some((relay, path)) = relay {
        // listen() left the umask at 077, so this socket is private too. A failed bind takes
        // the agent socket with it, and its own error is the one to report.
        let bound = host_service::remove_socket(path)
            .and_then(|()| UnixListener::bind(path))
            .inspect_err(|_| {
                let _ = host_service::remove_socket(listen);
            })?;

        host_service::accept(relay, bound, MAX_CONNECTIONS)?;
    }

    host_service::accept(filter, listener, MAX_CONNECTIONS)?;
    wake.read_exact(&mut [0; 1])?;

    if let Some((_, path)) = relay {
        host_service::remove_socket(path)?;
    }

    host_service::remove_socket(listen)
}

#[derive(Clone, Copy, PartialEq, ValueEnum)]
enum Mode {
    Confirm,
    Auto,
}

#[derive(clap::Parser)]
struct Cli {
    #[arg(long)]
    zenity: PathBuf,
    #[arg(long)]
    prompt_timeout: NonZeroU32,
    #[arg(long)]
    known_hosts: PathBuf,
    /// The tmux binary that shows prompts in the jail's tmux session.
    #[arg(long)]
    tmux: Option<PathBuf>,
    /// The program started, without arguments, when the upstream agent holds no key.
    #[arg(long)]
    unlock: Option<PathBuf>,
    /// The file with the phrase of the vault's unlock screen, which the jail's tmux session then
    /// shows. Given, it states that the unlock program reads a password from stdin.
    #[arg(long, requires = "unlock", value_parser = PathBufValueParser::new().try_map(absolute))]
    unlock_phrase: Option<PathBuf>,
    /// The socket of the read relay for git over SSH; without it there is no relay.
    #[arg(long, requires = "ssh", requires = "ssh_config")]
    relay: Option<PathBuf>,
    /// The ssh binary the relay runs, used as given.
    #[arg(long, requires = "relay", value_parser = PathBufValueParser::new().try_map(absolute))]
    ssh: Option<PathBuf>,
    /// The jail's ssh config, which the relay passes to ssh as `-F`.
    #[arg(long, requires = "relay", value_parser = PathBufValueParser::new().try_map(absolute))]
    ssh_config: Option<PathBuf>,
    mode: Mode,
    listen: PathBuf,
    upstream: PathBuf,
    unit: OsString,
    git_root: OsString,
}

fn main() {
    // SAFETY: no thread was started yet.
    unsafe { host_service::drop_ld() };

    host_prompt::prompt_subcommand();

    let args = <Cli as clap::Parser>::parse();
    let hosts = match fs::read_to_string(&args.known_hosts) {
        Ok(text) => known_hosts(&text),
        Err(e) => {
            eprintln!("ssh-filter: {}: {e}", args.known_hosts.display());
            process::exit(1);
        }
    };
    let prompt = Prompt::new(args.zenity, args.prompt_timeout.get()).with_tmux(args.tmux);
    let runtime = env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|runtime| runtime.is_absolute());
    let screen = args
        .unlock_phrase
        .zip(runtime)
        .map(|(phrase, runtime)| Screen {
            phrase,
            silence: Silence::new(&runtime, &args.unit),
        });
    let filter = Filter {
        auto: args.mode == Mode::Auto,
        window: Mutex::new(None),
        upstream: args.upstream,
        unit: args.unit.to_string_lossy().into_owned(),
        git_root: peer::cut(&peer::printable(args.git_root.as_bytes()), peer::ROW, false),
        proc: PathBuf::from("/proc"),
        prompt,
        hosts,
        unlock: args.unlock,
        unlock_timeout: Duration::from_secs(args.prompt_timeout.get().into()),
        screen,
        unlocking: Mutex::default(),
    };

    let filter: &'static Filter = Box::leak(Box::new(filter));
    let relay = args.relay.as_deref().map(|path| {
        let relay = Relay {
            filter,
            ssh: args.ssh.expect("clap requires it"),
            config: args.ssh_config.expect("clap requires it"),
        };

        (&*Box::leak(Box::new(relay)), path)
    });

    if let Err(e) = serve(filter, &args.listen, relay) {
        eprintln!("ssh-filter: {e}");
        process::exit(1);
    }
}
