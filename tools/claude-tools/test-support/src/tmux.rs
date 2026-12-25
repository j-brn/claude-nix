//! The fake tmux.

use std::fs;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

use crate::executable::{bash, install_executable};
use crate::wait::{WAIT, wait_until};

const FAKE_TMUX: &str = r#"#!@bash@
i=0
while [[ -e '@base@'/call.$i ]]; do i=$((i + 1)); done
printf '%s\0' "$@" > '@base@'/call.tmp
mv '@base@'/call.tmp '@base@'/call.$i
prefix=
if [[ $1 == -S ]]; then prefix=socket.; shift 2; fi
[[ $1 == -N ]] && shift
at='@base@'/${prefix}at.
if [[ $1 == switch-client && $(< '@base@'/switch-client.status) == 0 ]]; then printf %s "$5" > "$at${3//\//_}"; fi
case $1 in
  list-clients)
    if [[ ! -e '@base@'/$prefix$1.out ]]; then prefix=; fi
    while IFS= read -r line; do
      read -r _ _ _ home name <<< "$line"
      now=$home
      if [[ -n $name && -e $at${name//\//_} ]]; then now=$(< "$at${name//\//_}"); fi
      # The pane is in session $0.
      if [[ $2 != -t || ! $now =~ ^\$[1-9] ]]; then printf '%s\n' "${line/ "$home" / "$now" }"; fi
    done < '@base@'/"$prefix$1".out
    exit "$(< '@base@'/"$prefix$1".status)"
    ;;
  capture-pane | new-session | switch-client | display-message)
    if [[ ! -e '@base@'/$prefix$1.out ]]; then prefix=; fi
    cat '@base@'/"$prefix$1".out
    exit "$(< '@base@'/"$prefix$1".status)"
    ;;
  kill-session) exit 0 ;;
esac
exit 1
"#;

/// A fake tmux script in a test directory that records every run and answers
/// `list-clients`, `capture-pane`, `new-session`, `switch-client` and `display-message` from
/// files beside it; `kill-session` exits 0, and a leading `-N` is skipped. `list-clients -t`
/// leaves out a client that is not on session `$0`, as after a `switch-client`, and without `-t`
/// it names the session each client is on. A run with a leading
/// `-S <socket>` answers as `socket.<command>` when that was set. It never starts the prompt
/// program; a test plays that side with [`Tmux::connect`] or [`Tmux::answer`].
pub struct Tmux {
    base: PathBuf,
}

impl Tmux {
    /// Writes the script as `tmux` in `base`: client `/dev/pts/9` is attached to session
    /// `$0`, `capture-pane` prints two lines and a blank one, `new-session` makes session
    /// `$1`, `display-message` prints nothing, and every command exits 0.
    pub fn install(base: &Path) -> Self {
        let script = FAKE_TMUX
            .replace("@bash@", &bash().to_string_lossy())
            .replace("@base@", &base.to_string_lossy());
        let tmux = Self {
            base: base.to_path_buf(),
        };

        install_executable(&tmux.path(), &script);

        for (command, output) in [
            ("list-clients", "1 1 9 $0 /dev/pts/9\n"),
            ("capture-pane", "$ claude\nasks to run\n\n"),
            ("new-session", "$1\n"),
            ("switch-client", ""),
            ("display-message", ""),
        ] {
            tmux.set(command, output, 0);
        }

        tmux
    }

    /// Path of the script to pass as `--tmux`.
    pub fn path(&self) -> PathBuf {
        self.base.join("tmux")
    }

    /// Makes `command` print `output` and exit with `status`.
    pub fn set(&self, command: &str, output: &str, status: i32) {
        fs::write(self.base.join(format!("{command}.out")), output).unwrap();
        fs::write(
            self.base.join(format!("{command}.status")),
            status.to_string(),
        )
        .unwrap();
    }

    /// The arguments of every run of the script, in order.
    pub fn calls(&self) -> Vec<Vec<String>> {
        (0..)
            .map_while(|i| fs::read_to_string(self.base.join(format!("call.{i}"))).ok())
            .map(|args| args.split_terminator('\0').map(String::from).collect())
            .collect()
    }

    /// How many prompt sessions were made.
    pub fn showings(&self) -> usize {
        self.calls()
            .iter()
            .filter(|args| args.iter().any(|arg| arg == "new-session"))
            .count()
    }

    /// Connects, as the prompt program would, to the socket the latest `new-session` run
    /// named, waiting up to [`WAIT`] seconds for it to accept connections.
    pub fn connect(&self) -> UnixStream {
        let mut stream = None;

        let connected = wait_until(
            || {
                stream = self
                    .calls()
                    .iter()
                    .rev()
                    .find(|args| args.iter().any(|arg| arg == "new-session"))
                    .and_then(|args| UnixStream::connect(args.last()?).ok());
                stream.is_some()
            },
            WAIT,
        );

        assert!(connected, "no prompt socket to connect to");

        stream.unwrap()
    }

    /// Plays the prompt program: connects, reads the question, replies `reply` and a
    /// newline, and returns the question's fields.
    pub fn answer(&self, reply: &str) -> Vec<String> {
        let (mut stream, question) = self.question();

        stream.write_all(format!("{reply}\n").as_bytes()).unwrap();

        question
    }

    /// Connects and reads the question, and returns the stream and the question's fields.
    pub fn question(&self) -> (UnixStream, Vec<String>) {
        let mut stream = self.connect();
        let mut len = [0; 4];

        stream.read_exact(&mut len).unwrap();

        let mut question = vec![0; u32::from_be_bytes(len) as usize];

        stream.read_exact(&mut question).unwrap();
        let fields = String::from_utf8(question)
            .unwrap()
            .split('\0')
            .map(String::from)
            .collect();

        (stream, fields)
    }
}
