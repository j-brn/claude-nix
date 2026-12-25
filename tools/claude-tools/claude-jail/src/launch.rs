//! The launcher: checks the egress filter and the session root, starts the host services and runs
//! claude in the jail unit.

use std::ffi::{OsStr, OsString};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::{env, fs, process};

use host_service::task;

use crate::config::{Config, fetch_mode, host_exec_mode, prompt_mode, ssh_mode, task_role};
use crate::exit::{fail, fatal};
use crate::gpu::gpu_nodes;
use crate::jail::Jail;
use crate::mcp_servers::refuse_undeclared_mcp_servers;
use crate::mounts::Mounts;
use crate::preset::preset;
use crate::repository::session_name;
use crate::root::{git_root, refuse_symlinked_cwd, role_checks};
use crate::services::{start_host_broker, start_ssh_filter};
use crate::task_binds::{TaskBinds, meta_roots, task_env};
use crate::wrap::{read_args, wrap};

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
    let meta_roots = meta_roots(&role, &host_exec, &task_binds.read_only);
    let (ssh_mode, upstream) = ssh_mode(&config, &role, !wraps);
    let relay = fetch_mode(&config) == "relay" && ssh_mode != "off";

    require_egress(&config);
    refuse_undeclared_mcp_servers(&config, &home);

    let mut mounts = Mounts::assemble(&config, &home, &git_root, root, task_binds, !wraps);
    let (preset, gateway_key) = preset(&config, &home, &role);

    if let Some(key) = &gateway_key {
        mounts.read_only.push(key.clone());
    }

    let runtime = runtime_dir();
    let pid = process::id();
    let args = match jail_args {
        Some(path) => read_args(&runtime, Path::new(&path)).unwrap_or_else(|e| fail(&e)),
        None if wraps => wrap(
            &config,
            &runtime,
            pid,
            &exe,
            config_path,
            args,
            &session_name(&git_root),
        ),
        None => args.to_vec(),
    };
    let tmux = (prompt == "terminal").then_some(config.tmux.as_str());
    let unit = format!("claude-jail-{pid}");
    let mut jail = Jail {
        config: &config,
        config_path: config_path.to_path_buf(),
        exe,
        pid,
        home,
        cwd,
        rt: runtime.join("claude-net").join(&unit),
        unit,
        path: env::var_os("PATH").unwrap_or_default(),
        pass_env: config.passed_env(),
        bind: mounts.bind,
        gpu,
        read_only: mounts.read_only,
        gateway_key,
        preset_env: &preset.env,
        agent_sock: PathBuf::new(),
        fetch_sock: None,
        host_sock: PathBuf::new(),
        task_env: task_env(&role),
        held: mounts.held,
    };

    start_services(
        &mut jail,
        (&ssh_mode, &upstream, relay),
        &host_exec,
        &git_root,
        &runtime,
        tmux,
        meta_roots.as_deref(),
    );
    run(&config, &jail, &args);
}

fn start_services(
    jail: &mut Jail,
    (ssh_mode, upstream, relay): (&str, &OsStr, bool),
    host_exec: &str,
    git_root: &Path,
    runtime: &Path,
    tmux: Option<&str>,
    meta: Option<&[PathBuf]>,
) {
    if ssh_mode != "off" {
        let dir = runtime.join("claude-ssh");

        (jail.agent_sock, jail.fetch_sock) = start_ssh_filter(
            jail.config,
            (ssh_mode, upstream),
            git_root,
            &dir,
            &jail.unit,
            tmux,
            relay,
        );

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
            jail.config,
            git_root,
            runtime,
            &jail.unit,
            &sources,
            tmux,
            meta.and(git_root.file_name()),
        );
        jail.bind
            .push((jail.host_sock.clone(), jail.host_sock.clone()));
    }
}

fn require_egress(config: &Config) {
    for unit in ["claude-egress", "claude-onlink"] {
        if !config.systemctl(&["is-active", "--quiet", unit]) {
            fatal(&format!(
                "{unit} is not active; the jail's egress would be unfiltered."
            ));
        }
    }
}

fn runtime_dir() -> PathBuf {
    let Some(runtime) = env::var_os("XDG_RUNTIME_DIR").filter(|dir| !dir.is_empty()) else {
        eprintln!("claude-jail: XDG_RUNTIME_DIR: parameter null or not set");
        process::exit(127);
    };

    PathBuf::from(runtime)
}

fn run(config: &Config, jail: &Jail, args: &[OsString]) -> ! {
    let mut run = jail.systemd_run(args).spawn().unwrap_or_else(|e| {
        eprintln!("claude-jail: {}: {e}", config.systemd_run);
        process::exit(127);
    });

    jail.watch(&mut run);

    let status = run
        .wait()
        .unwrap_or_else(|e| fail(&format!("systemd-run: {e}")));

    process::exit(
        status
            .code()
            .or_else(|| status.signal().map(|signal| 128 + signal))
            .unwrap_or(1),
    );
}
