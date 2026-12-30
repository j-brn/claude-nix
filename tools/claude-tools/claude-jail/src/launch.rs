//! The launcher: checks the egress filter and the session root, starts the host services and runs
//! claude in the jail unit.

use std::ffi::{OsStr, OsString};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::{env, fs, io, process};

use host_service::{job, prompt, task, without_ld};

use crate::config::{Config, fetch_mode, host_exec_mode, prompt_mode, ssh_mode, task_role};
use crate::exit::{fail, fatal};
use crate::gpu::gpu_nodes;
use crate::held::identify;
use crate::jail::Jail;
use crate::job::name_running;
use crate::mcp_servers::refuse_undeclared_mcp_servers;
use crate::mounts::Mounts;
use crate::net::{is_alive, parse_pid};
use crate::preset::preset;
use crate::root::{
    git_root, refuse_bound_phrase, refuse_bound_runtime, refuse_symlinked_cwd, role_checks,
};
use crate::services::{
    SSH_DIR, SshAccess, remove_grant, remove_stale, start_host_broker, start_ssh_filter,
};
use crate::task_binds::{TaskBinds, meta_roots, task_env};
use crate::wrap::{read_args, wrap, write_private};

pub(crate) fn main(config_path: &Path, args: &[OsString]) -> ! {
    let config: Config =
        crate::config::load(config_path).unwrap_or_else(|e| fail(&format!("{e:#}")));
    let exe = env::current_exe().unwrap_or_else(|e| fail(&format!("own path: {e}")));
    let cwd = env::current_dir().unwrap_or_else(|e| fail(&format!("current directory: {e}")));
    let home = PathBuf::from(env::var_os("HOME").unwrap_or_default());

    refuse_symlinked_cwd(&cwd);

    let role = task_role();
    let host_exec = host_exec_mode(&config);
    let prompt = prompt_mode(&config);
    let gpu = gpu_nodes();
    let jail_args = env::var_os("CLAUDE_JAIL_ARGS").filter(|path| !path.is_empty());
    // A launch that runs again in tmux leaves its warnings to the run the pane shows.
    let wraps = jail_args.is_none() && host_service::wraps(&prompt);

    role_checks(&config, &role, &host_exec);

    let task_root = fs::canonicalize(home.join(task::ROOT)).ok();
    let (git_root, root) = git_root(&config, &role, &cwd, &home, task_root.as_deref(), !wraps);
    let task_binds = TaskBinds::from_env(&role, &home, task_root, config.projects_dir.as_deref());
    let task_id = task_binds.task_id(&role, &git_root);
    let meta_roots = meta_roots(&role, &host_exec, &task_binds.read_only);
    let (ssh_mode, upstream) = ssh_mode(&config, &role, !wraps);
    let relay = fetch_mode(&config) == "relay" && ssh_mode != "off";

    require_egress(&config);
    refuse_undeclared_mcp_servers(&config, &home);

    let mut mounts = Mounts::assemble(&config, &home, &git_root, root, task_binds, !wraps);
    let (preset, gateway_key) = preset(&config, &home, &role);

    let gateway_key = gateway_key.map(|(key, file)| {
        mounts.read_only.push(key.clone());
        mounts.held.extend(identify(vec![(key.clone(), file)]));

        key
    });

    refuse_bound_phrase(&config, &home, &mounts.bind, &mounts.read_only);

    let runtime = runtime_dir();

    refuse_bound_runtime(&runtime, &mounts);

    let pid = process::id();
    let args = match jail_args {
        Some(path) => read_args(&runtime, Path::new(&path)).unwrap_or_else(|e| fail(&e)),
        None if wraps => wrap(&config, &runtime, &exe, config_path, args, &git_root, &home),
        None => args.to_vec(),
    };
    let tmux = (prompt == "terminal").then_some(config.tmux.as_str());
    let unit = format!("{}{pid}", job::SESSION_PREFIX);
    let access = SshAccess {
        upstream,
        relay,
        scope: task_id.unwrap_or_else(|| unit.clone().into()),
        owner: role != "child",
    };
    let mut jail = Jail {
        config: &config,
        config_path: config_path.to_path_buf(),
        exe,
        id: pid.to_string(),
        home,
        cwd,
        rt: runtime.join("claude-net").join(&unit),
        unit,
        job: None,
        path: env::var_os("PATH").unwrap_or_default(),
        pass_env: config.passed_env(),
        bind: mounts.bind,
        gpu,
        read_only: mounts.read_only,
        gateway_key,
        preset_env: &preset.env,
        ssh_mode,
        agent_sock: PathBuf::new(),
        fetch_sock: None,
        host_sock: PathBuf::new(),
        task_env: task_env(&role),
        held: mounts.held,
    };

    start_services(
        &mut jail,
        &access,
        &host_exec,
        &git_root,
        &runtime,
        tmux,
        meta_roots.as_deref(),
    );
    run(&config, &jail, &args, &git_root, &runtime);
}

fn start_services(
    jail: &mut Jail,
    access: &SshAccess,
    host_exec: &str,
    git_root: &Path,
    runtime: &Path,
    tmux: Option<&str>,
    meta: Option<&[PathBuf]>,
) {
    // It would silence the unlock screen for a session that never denied one.
    if jail.config.unlock_phrase_file.is_some() {
        let marker = format!("{}{}", jail.unit, prompt::UNLOCK_DENIED);

        remove_stale(&runtime.join(prompt::DIR).join(marker));
    }

    let dir = runtime.join(SSH_DIR);

    if jail.ssh_mode == "off" {
        // No filter of this session removes what the last one of its scope left when it was killed.
        if access.owner {
            remove_grant(&access.grant(&dir));
        }
    } else {
        (jail.agent_sock, jail.fetch_sock) = start_ssh_filter(jail, access, git_root, &dir, tmux);

        for sock in [&jail.agent_sock].into_iter().chain(&jail.fetch_sock) {
            jail.bind.push((sock.clone(), sock.clone()));
        }
    }

    if host_exec == "on" {
        let sources: Vec<_> = jail
            .bind
            .iter()
            .map(|(source, _)| source.clone())
            .chain(meta.into_iter().flatten().cloned())
            .collect();

        jail.host_sock = start_host_broker(
            jail,
            git_root,
            runtime,
            &sources,
            tmux,
            meta.and(git_root.file_name()),
        );
        jail.bind
            .push((jail.host_sock.clone(), jail.host_sock.clone()));
    }
}

// agent-sweep reads the record, and sweeps nothing while a session without one runs.
fn record_session(config: &Config, runtime: &Path, unit: &str, git_root: &Path) {
    use std::os::unix::ffi::OsStrExt;

    let dir = runtime.join(job::SESSIONS);

    if !host_service::private_dir(&dir) {
        fatal(&format!(
            "{dir:?} is not a directory of yours that only you can access; fix it, then launch \
             again."
        ));
    }

    if let Err(e) = remove_ended(config, &dir) {
        fatal(&format!(
            "cannot remove old session records in {dir:?}: {e}."
        ));
    }

    // The unit of a killed launcher can outlive it, and its pid can come back.
    if !is_inactive(config, unit) {
        fatal(&format!(
            "cannot tell that {unit}.service is inactive, so an earlier session may still run in \
             it; launch again."
        ));
    }

    let file = dir.join(format!("{unit}.service"));
    let new = file.with_extension("tmp");

    // An earlier launcher with this pid may have left it; the write below reports any other failure.
    let _ = fs::remove_file(&new);

    if let Err(e) =
        write_private(&new, git_root.as_os_str().as_bytes()).and_then(|()| fs::rename(&new, &file))
    {
        fatal(&format!("cannot write the session record {file:?}: {e}."));
    }
}

fn remove_ended(config: &Config, dir: &Path) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        let Some(unit) = path.file_stem().and_then(OsStr::to_str) else {
            continue;
        };
        let pid = unit.strip_prefix(job::SESSION_PREFIX).and_then(parse_pid);

        if pid.is_none_or(is_alive) || !is_inactive(config, unit) {
            continue;
        }

        // Another launch may have removed it first.
        if let Err(e) = fs::remove_file(&path)
            && e.kind() != io::ErrorKind::NotFound
        {
            return Err(e);
        }
    }

    Ok(())
}

// systemd also calls a unit inactive that it does not know.
fn is_inactive(config: &Config, unit: &str) -> bool {
    without_ld(&mut Command::new(&config.systemctl))
        .args(["--user", "show", "-P", "ActiveState"])
        .arg(format!("{unit}.service"))
        .stderr(Stdio::inherit())
        .output()
        .is_ok_and(|output| output.status.success() && output.stdout == b"inactive\n")
}

pub(crate) fn require_egress(config: &Config) {
    for unit in ["claude-egress", "claude-onlink"] {
        if !config.systemctl(&["is-active", "--quiet", unit]) {
            fatal(&format!(
                "{unit} is not active; the jail's egress would be unfiltered."
            ));
        }
    }
}

pub(crate) fn runtime_dir() -> PathBuf {
    let Some(runtime) = env::var_os("XDG_RUNTIME_DIR").filter(|dir| !dir.is_empty()) else {
        eprintln!("claude-jail: XDG_RUNTIME_DIR: parameter null or not set");
        process::exit(127);
    };

    PathBuf::from(runtime)
}

fn run(config: &Config, jail: &Jail, args: &[OsString], git_root: &Path, runtime: &Path) -> ! {
    record_session(config, runtime, &jail.unit, git_root);

    let mut run = jail.systemd_run(args).spawn().unwrap_or_else(|e| {
        eprintln!("claude-jail: {}: {e}", config.systemd_run);
        process::exit(127);
    });

    jail.watch(&mut run);

    let status = run
        .wait()
        .unwrap_or_else(|e| fail(&format!("systemd-run: {e}")));

    name_running(config, &jail.home, git_root);

    process::exit(
        status
            .code()
            .or_else(|| status.signal().map(|signal| 128 + signal))
            .unwrap_or(1),
    );
}
