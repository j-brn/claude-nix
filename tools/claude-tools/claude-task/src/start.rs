//! The user's entry on the host: checks a task and its repositories, asks for confirmation,
//! creates the task's directories, and runs its launcher and its meta orchestrator.

use std::env;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use clap::Args;
use host_service::{json_string, task};

use crate::clear::clear;
use crate::config::Config;
use crate::files::{env_dir, lock, private_dir, user_dir};
use crate::list::{list, task_title};
use crate::meta::{Meta, show_task, wrap};
use crate::question::confirmed;
use crate::request::brief_name;
use crate::resolve::{
    Repo, canonical, check_repo, recorded_members, repositories, resolve_task, task_root,
};
use crate::serve::{ServedTask, start_launcher};
use crate::task_id::{check_argument, create_id, new_id};
use crate::trust::{folder_trust, record_trust};

#[derive(Args)]
pub(crate) struct Start {
    /// The configuration file of the tools and timeouts the task uses.
    config: PathBuf,
    /// The task's name or id; without it a discovery task starts under a generated id.
    task: Option<String>,
    /// The repositories the task's child sessions may work in; without any the
    /// meta orchestrator proposes them and each launch request confirms them.
    repos: Vec<PathBuf>,
    /// A handoff in `~/.claude/handoffs/meta/` the meta orchestrator plans the task from.
    #[arg(long, value_name = "HANDOFF")]
    from: Option<PathBuf>,
    /// Prints one line per task, sorted by id, and starts nothing: `<id> <name or -> <meta or ->
    /// <slug>...` for a task with a meta or child session running, else `<id> <name or ->
    /// <inactive or done> <session>=<done>/<total>... <last status.md change or ->`, with
    /// `<session>=-` for a session without a usable `status.md`.
    #[arg(long, conflicts_with_all = ["task", "repos", "from", "clear"])]
    list: bool,
    /// Deletes every finished task that no launcher or tmux server uses, after one
    /// confirmation: its task, state and out directories, its runtime directory, socket and
    /// name; repositories, folder trust and handoffs stay.
    #[arg(long, conflicts_with_all = ["task", "repos", "from", "list"])]
    clear: bool,
}

/// What a start creates and runs, checked before the user is asked.
struct Setup {
    config_file: PathBuf,
    config: Config,
    prompt_mode: String,
    home: PathBuf,
    runtime: PathBuf,
    task_root: PathBuf,
    /// The argument that names the task; without it the id is generated.
    task: Option<String>,
    id: String,
    task_line: Option<String>,
    repos: Vec<Repo>,
    /// The repositories recorded for a discovery task.
    members: Vec<Repo>,
    /// The projects directory a discovery task may read.
    projects: Option<String>,
    handoff: Option<String>,
}

/// The task directory a start created, under the canonical task root.
struct Created {
    root: String,
    dir: String,
    title: String,
}

pub(crate) fn run(args: Start) -> Result<(), String> {
    if args.list {
        return list(&args.config);
    }

    if args.clear {
        return clear(&args.config);
    }

    let setup = Setup::new(args)?;

    if host_service::wraps(&setup.prompt_mode) {
        return wrap(&setup.config, &setup.runtime, setup.arguments());
    }

    let untrusted = setup.confirm()?;
    let created = setup.create()?;

    setup.trust(&created, untrusted);

    let exe = env::current_exe().map_err(|e| format!("own path: {e}"))?;

    show_task(&setup.config, &exe, &setup.id);
    start_launcher(
        &setup.config,
        &exe,
        &setup.runtime,
        &ServedTask {
            root: &created.root,
            id: &setup.id,
            repos: &setup.repos,
        },
    )?;

    Err(Meta {
        task_dir: &created.dir,
        title: &created.title,
        repos: &setup.repos,
        handoff: setup.handoff.as_deref(),
        projects: setup.projects.as_deref(),
    }
    .exec(&setup.config))
}

impl Setup {
    fn new(args: Start) -> Result<Self, String> {
        if let Some(task) = &args.task {
            check_argument(task)?;
        }

        let config = Config::load(&args.config)?;
        let home = env_dir("HOME")?;
        let runtime = env_dir("XDG_RUNTIME_DIR")?;
        let repos = given_repos(&args.repos)?;
        let projects = canonical(&config.projects_dir)?;

        for repo in &repos {
            check_repo(&projects, repo)
                .map_err(|reason| format!("repository {}: {reason}", json_string(&repo.path)))?;
        }

        let handoff = args
            .from
            .as_deref()
            .map(|from| check_handoff(from, &home))
            .transpose()?;

        let task_root = home.join(task::ROOT);
        let id = match &args.task {
            Some(task) => resolve_task(&task_root, task)?,
            None => new_id(&task_root)?,
        };
        let named = args.task.as_ref().filter(|task| **task != id);

        // The meta orchestrator chose the name, so it must not take over a start meant as new.
        if let Some(name) = named
            && (!repos.is_empty() || args.from.is_some())
        {
            return Err(format!(
                "{} is the name its meta orchestrator gave task {id}; choose another task name \
                 for a new task. claude-meta {name} alone resumes that task",
                json_string(name)
            ));
        }

        let task_line = match named {
            Some(name) => Some(format!(
                "Task: {name} ({id}), an existing task named by its meta orchestrator"
            )),
            None if args.task.is_some() => given_name_line(&task_root, &id),
            None => None,
        };
        let members = if repos.is_empty() {
            checked_members(&task_root.join(format!("{id}.state/repos")), &projects)?
        } else {
            Vec::new()
        };
        let projects = repos.is_empty().then(|| utf8_path(&projects)).transpose()?;
        let prompt_mode = host_service::prompt_mode(&config.prompt_mode)
            .ok_or("CLAUDE_PROMPT or promptMode must be terminal or dialog.")?;

        Ok(Self {
            config_file: args.config,
            config,
            prompt_mode,
            home,
            runtime,
            task_root,
            task: args.task,
            id,
            task_line,
            repos,
            members,
            projects,
            handoff,
        })
    }

    /// The arguments that run this start again, with every path resolved.
    fn arguments(&self) -> Vec<OsString> {
        let mut arguments = vec!["start".into(), self.config_file.clone().into()];

        if let Some(file) = &self.handoff {
            arguments.extend(["--from".into(), file.into()]);
        }

        arguments.push("--".into());
        arguments.extend(self.task.iter().map(Into::into));
        arguments.extend(self.repos.iter().map(|repo| repo.path.clone().into()));
        arguments
    }

    /// The task directory as the prompt names it, before it exists and has a real path.
    fn announced_dir(&self) -> String {
        self.task_root.join(&self.id).to_string_lossy().into_owned()
    }

    /// The task directory and its out directories, as the prompt names them.
    fn task_paths(&self) -> Vec<String> {
        let dir = self.announced_dir();
        let out = format!("{dir}.out");
        let sessions: Vec<String> = self
            .repos
            .iter()
            .map(|repo| format!("{out}/{}", repo.slug))
            .collect();

        [dir, out].into_iter().chain(sessions).collect()
    }

    fn claude_json(&self) -> PathBuf {
        self.home.join(".claude.json")
    }

    /// Asks the user and returns the paths the prompt said folder trust is recorded for.
    fn confirm(&self) -> Result<Vec<String>, String> {
        let claude_json = self.claude_json();
        let untrusted = folder_trust(
            &claude_json,
            self.repos
                .iter()
                .map(|repo| repo.path.clone())
                .chain(self.task_paths())
                .collect(),
        );

        if let Some(line) = &self.task_line {
            println!("{line}");
        }
        println!("Task directory: {}", self.announced_dir());

        if self.repos.is_empty() && self.members.is_empty() {
            println!("Repositories: none chosen yet");
        } else {
            println!("Repositories:");
        }

        for repo in self.repos.iter().chain(&self.members) {
            println!("  {}  {}", repo.slug, repo.path);
        }

        if let Some(dir) = &self.projects {
            println!(
                "Discovery task: the meta orchestrator can read everything under {dir}, untracked \
                 files included, and has internet access. It proposes the repositories; every \
                 launch asks on the host first."
            );
        }

        if !untrusted.is_empty() {
            println!(
                "Folder trust will be recorded in {} for:",
                claude_json.display()
            );

            for path in &untrusted {
                println!("  {path}");
            }
        }

        if !confirmed("Start the meta orchestrator? [y/N] ") {
            return Err("not confirmed; nothing was created".into());
        }

        Ok(untrusted)
    }

    fn create(&self) -> Result<Created, String> {
        let made = |path: &Path| private_dir(path).map_err(|e| format!("{}: {e}", path.display()));

        made(&self.task_root)?;

        let root = task_root(&self.task_root)?;

        if self.task.is_none() {
            create_id(Path::new(&root), &self.id)?;
        }

        let dir = format!("{root}/{}", self.id);

        // A jail owns the inside of these directories and may change their mode.
        let owned = |path: &str| {
            user_dir(Path::new(path))
                .map(drop)
                .map_err(|e| format!("{path}: {e}"))
        };

        owned(&dir)?;
        made(Path::new(&format!("{dir}.state")))?;
        made(Path::new(&format!("{dir}.out")))?;

        for repo in self.repos.iter().chain(&self.members) {
            owned(&format!("{dir}.out/{}", repo.slug))?;
        }

        let title = task_title(Path::new(&root), &self.id);

        drop(lock(&format!("{dir}.state/lock"), &title)?);

        Ok(Created { root, dir, title })
    }

    /// Records folder trust for `untrusted`; a failure only warns.
    fn trust(&self, created: &Created, mut untrusted: Vec<String>) {
        if created.dir != self.announced_dir() {
            let task_paths = self.task_paths();
            let before = untrusted.len();

            untrusted.retain(|path| !task_paths.contains(path));

            if untrusted.len() < before {
                eprintln!(
                    "Warning: folder trust was not recorded for the task directory and its out \
                     directories, since it resolves to {}; the meta orchestrator and its \
                     children may stop at the folder-trust dialog.",
                    created.dir
                );
            }
        }

        let recorded = if untrusted.is_empty() {
            Ok(())
        } else {
            record_trust(&self.claude_json(), &untrusted)
        };

        if let Err(reason) = recorded {
            eprintln!(
                "Warning: folder trust was not recorded ({reason}); a session may stop at the \
                 folder-trust dialog."
            );
        }
    }
}

fn given_repos(given: &[PathBuf]) -> Result<Vec<Repo>, String> {
    let mut paths = Vec::new();

    for path in given {
        let real = canonical(path)?;

        paths.push(real.to_str().map(String::from).ok_or_else(|| {
            format!(
                "invalid repository {}",
                json_string(&real.to_string_lossy())
            )
        })?);
    }

    repositories(paths)
}

fn given_name_line(root: &Path, id: &str) -> Option<String> {
    if !task::is_generated(id.as_bytes()) {
        return None;
    }

    task::name_of(root, id)
        .ok()
        .flatten()
        .map(|name| format!("Task: {name} ({id})"))
}

/// The repositories recorded in `file`, checked again, since one may have changed since then.
fn checked_members(file: &Path, projects: &Path) -> Result<Vec<Repo>, String> {
    let file = file.to_string_lossy();
    let members = recorded_members(&file)?;

    for member in &members {
        check_repo(projects, member).map_err(|reason| {
            format!(
                "repository {} in {file}: {reason}",
                json_string(&member.path)
            )
        })?;
    }

    Ok(members)
}

fn utf8_path(path: &Path) -> Result<String, String> {
    path.to_str()
        .map(String::from)
        .ok_or_else(|| format!("{}: not UTF-8", path.display()))
}

fn check_handoff(from: &Path, home: &Path) -> Result<String, String> {
    // Taken literally: every jail can write ~/.claude and swap this directory for a symlink.
    let dir = canonical(home)?.join(".claude/handoffs/meta");
    let refused = || {
        format!(
            "--from {}: not a regular file named [a-z0-9-]+.md in {}",
            from.display(),
            dir.display()
        )
    };
    let (file, real) = host_service::open_held(from).map_err(|_| refused())?;

    if real.parent() != Some(dir.as_path())
        || !real
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(brief_name)
        || !file.metadata().is_ok_and(|meta| meta.is_file())
    {
        return Err(refused());
    }

    real.into_os_string().into_string().map_err(|_| refused())
}
