//! Launches into repositories in which a job runs.

use std::fs;

use crate::fixture::{
    Launcher, add_job, job_unit, launch, line, reply, session_unit, set_job_state, unit,
};

const ID: &str = "1766620800-42";
const RUNNING: &str = "active running 0 0";
const PARAGRAPH: &str = "These jobs run on beside the sessions, and each can change the files\n\
                         of its repository:\n";

fn units(l: &Launcher, units: &[String]) {
    fs::write(l.file("units"), units.join("\n")).unwrap();
}

#[test]
fn a_running_job_is_named_and_blocks_no_launch() {
    let l = Launcher::start();
    let (app, lib) = (l.repo("app"), l.repo("lib.rs"));

    add_job(
        &l.fx.base.join("home"),
        ID,
        "train",
        &format!("{app}/sub"),
        true,
    );
    set_job_state(&l.fx.short, ID, RUNNING);
    // Without a record the unit's name stands for the job's.
    set_job_state(&l.fx.short, "7-1", "deactivating stop-sigterm 0 0");
    set_job_state(&l.fx.short, "8-1", "active exited 1 0");
    set_job_state(&l.fx.short, "9-1", RUNNING);
    units(
        &l,
        &[
            job_unit(ID, &format!("{app}/sub")),
            job_unit("7-1", &app),
            job_unit("8-1", &app),
            job_unit("9-1", &format!("{app}-other")),
        ],
    );
    l.jail_appears(&app, "app");
    l.jail_appears(&lib, "lib_rs");

    assert_eq!(
        l.task_launch(&launch(&[(&app, "brief-1.md"), (&lib, "brief-1.md")])),
        (0, reply(&[&app, &lib], &[]), String::new())
    );

    let prompt = &l.fx.zenity.prompts()[0];

    assert!(
        prompt.contains(&format!(
            "\n\n{PARAGRAPH}  {app}: train\n  {app}: claude-job-7-1.service\n\nEach child can"
        )),
        "{prompt}"
    );
    // Only the jobs of the repository are asked for, and none for the other launch.
    assert!(
        l.states_calls()
            .iter()
            .all(|call| call.contains(ID) && !call.contains("9-1")),
        "{:?}",
        l.states_calls()
    );
}

#[test]
fn a_jail_beside_a_job_still_refuses() {
    let l = Launcher::start();
    let app = l.repo("app");

    set_job_state(&l.fx.short, ID, RUNNING);

    for jail in [unit(&app), session_unit(&app, &l.out("lib_rs"))] {
        units(&l, &[job_unit(ID, &app), jail]);
        assert_eq!(
            l.exchange(&line(&[(&app, "brief-1.md")])),
            reply(&[], &[(&app, "a jail runs in the repository")])
        );
    }
    assert!(l.fx.zenity.prompts().is_empty());
}

#[test]
fn a_job_whose_state_is_not_known_refuses() {
    let l = Launcher::start();
    let app = l.repo("app");
    let request = line(&[(&app, "brief-1.md")]);
    let failed = reply(&[], &[(&app, "systemctl failed")]);

    set_job_state(&l.fx.short, ID, RUNNING);
    units(&l, &[job_unit(ID, &app)]);
    fs::write(l.file("states-fail"), "").unwrap();
    assert_eq!(l.exchange(&request), failed);

    fs::remove_file(l.file("states-fail")).unwrap();
    // A path that forges a line refuses the output as a whole.
    units(&l, &[job_unit(ID, &format!("{app}/x\nBindPaths=/y"))]);
    assert_eq!(l.exchange(&request), failed);
    assert!(l.fx.zenity.prompts().is_empty());
}

#[test]
fn a_job_that_started_during_the_prompt_is_named_at_the_next_one() {
    let l = Launcher::start();
    let app = l.repo("app");
    let request = launch(&[(&app, "brief-1.md")]);

    add_job(&l.fx.base.join("home"), ID, "train", &app, false);
    set_job_state(&l.fx.short, ID, RUNNING);
    l.fx.zenity.set(
        "hook",
        &format!(
            "printf '%s' '{}' > '{}'\n",
            job_unit(ID, &app),
            l.file("units").display()
        ),
    );

    assert_eq!(
        l.task_launch(&request),
        (
            1,
            reply(
                &[],
                &[(&app, "a job started in the repository during the prompt")]
            ),
            String::new()
        )
    );
    assert!(l.tmux_calls().is_empty());
    assert_eq!(l.used(), None);

    l.fx.zenity.set("hook", "");
    l.jail_appears(&app, "app");
    assert_eq!(
        l.task_launch(&request),
        (0, reply(&[&app], &[]), String::new())
    );

    let prompts = l.fx.zenity.prompts();

    assert!(!prompts[0].contains(PARAGRAPH), "{}", prompts[0]);
    assert!(
        prompts[2].contains(&format!("{PARAGRAPH}  {app}: train\n\n")),
        "{}",
        prompts[2]
    );
}
