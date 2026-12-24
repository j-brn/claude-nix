use std::fs;
use std::fs::DirBuilder;
use std::os::unix::fs::{DirBuilderExt, symlink};

use crate::fixture::{
    GENERATED, Home, NOT_CONFIRMED, TASK, answered_while_open, assert_meta_argv, generated_ids,
    mode, root_entries, text,
};

#[test]
fn start_without_a_task_starts_a_discovery_task_under_a_generated_id() {
    let fx = Home::new();
    let root = fx.root();
    let plan = fx.handoffs().join("plan.md").display().to_string();

    fs::write(&plan, "# plan\n").unwrap();

    let output = fx.start(&[], "n\n");

    assert_eq!(text(&output.stderr), NOT_CONFIRMED);
    assert!(
        text(&output.stdout).starts_with(&format!("Task directory: {}/task-", root.display())),
        "{}",
        text(&output.stdout)
    );
    assert!(!fx.home.join(".local").exists());

    let output = fx.start(&[], "y\n");

    assert!(output.status.success(), "{}", text(&output.stderr));

    let first = generated_ids(&root).pop().unwrap();
    let dir = format!("{}/{first}", root.display());

    assert_eq!(first.len(), "task-MMDD-HHMM".len(), "{first}");
    assert!(
        text(&output.stdout).starts_with(&format!(
            "Task directory: {dir}\nRepositories: none chosen yet\nDiscovery task: "
        )),
        "{}",
        text(&output.stdout)
    );
    assert_eq!(fx.list("cat-argv").last(), Some(&first));
    assert_eq!(fx.claude_env()["CLAUDE_TASK_DIR"], dir);
    assert_eq!(mode(&dir), 0o700);

    let output = fx.start(&["--from", &plan], "y\n");

    assert!(output.status.success(), "{}", text(&output.stderr));

    let ids = generated_ids(&root);
    let second = ids.iter().find(|id| **id != first).unwrap();

    // The minute may turn between the two starts, which gives the next minute's id.
    assert!(
        *second == format!("{first}-2") || second.len() == first.len(),
        "{ids:?}"
    );
    assert_eq!(ids.len(), 2, "{ids:?}");
    assert_eq!(fx.list("cat-argv").last(), Some(second));
    assert_meta_argv(
        &fx,
        second,
        &[format!(
            "Read the handoff at {plan} and plan the cross-repository task it describes."
        )],
    );
}

#[test]
fn start_resumes_a_task_by_its_name_or_id_and_shows_the_name() {
    let fx = Home::new();
    let (app, root) = (fx.repo("projects/app"), fx.root());
    let dir = format!("{}/{GENERATED}", root.display());

    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .unwrap();
    symlink(GENERATED, root.join("alpha")).unwrap();

    for (args, line) in [
        (
            vec!["alpha"],
            format!("Task: alpha ({GENERATED}), an existing task named by its meta orchestrator"),
        ),
        (vec![GENERATED], format!("Task: alpha ({GENERATED})")),
        (vec![GENERATED, &app], format!("Task: alpha ({GENERATED})")),
    ] {
        let output = fx.start(&args, "n\n");

        assert_eq!(text(&output.stderr), NOT_CONFIRMED, "{args:?}");
        assert!(
            text(&output.stdout).starts_with(&format!("{line}\nTask directory: {dir}\n")),
            "{args:?}: {}",
            text(&output.stdout)
        );
    }

    for (args, tail) in [
        (vec!["alpha"], vec![GENERATED]),
        (vec![GENERATED], vec![GENERATED]),
        (vec![GENERATED, &app], vec![GENERATED, &app]),
    ] {
        let output = fx.start(&args, "y\n");

        assert!(output.status.success(), "{}", text(&output.stderr));
        let tail: Vec<String> = tail.iter().map(|arg| arg.to_string()).collect();

        assert!(fx.list("cat-argv").ends_with(&tail), "{args:?}");
        assert_eq!(fx.claude_env()["CLAUDE_TASK_DIR"], dir);
        assert_meta_argv(&fx, &format!("alpha ({GENERATED})"), &[]);
    }
    assert_eq!(generated_ids(&root), [GENERATED]);
    assert!(root.join("alpha").is_symlink());
}

#[test]
fn a_generated_id_taken_while_the_prompt_is_open_refuses_the_start() {
    let fx = Home::new();
    let root = fx.root();
    let mut id = String::new();

    let (_, output) = answered_while_open(&mut fx.start_command(&[]), "y\n", |shown| {
        id = shown
            .lines()
            .next()
            .unwrap()
            .rsplit('/')
            .next()
            .unwrap()
            .to_string();
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(root.join(&id))
            .unwrap();
    });

    assert!(id.starts_with("task-"), "{id}");
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        text(&output.stderr),
        format!("claude-task: {id} was taken while the prompt was open; run claude-meta again\n")
    );
    assert_eq!(root_entries(&root), [id]);
    assert!(!fx.file("cat-argv").exists());
}

#[test]
fn a_name_with_repositories_or_a_handoff_is_refused() {
    let fx = Home::new();
    let root = fx.root();
    let plan = fx.handoffs().join("plan.md").display().to_string();
    let claude_json = fs::read(fx.home.join(".claude.json")).unwrap();

    fs::write(&plan, "# plan\n").unwrap();
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(root.join(GENERATED))
        .unwrap();
    symlink(GENERATED, root.join("alpha")).unwrap();

    for args in [
        vec!["alpha", &fx.repo("projects/app")],
        vec!["alpha", "--from", &plan],
    ] {
        let output = fx.start(&args, "y\n");

        assert_eq!(output.status.code(), Some(1), "{args:?}");
        assert_eq!(output.stdout, b"", "{args:?}");
        assert_eq!(
            text(&output.stderr),
            format!(
                "claude-task: \"alpha\" is the name its meta orchestrator gave task \
                 {GENERATED}; choose another task name for a new task. claude-meta alpha alone \
                 resumes that task\n"
            )
        );
    }
    assert_eq!(root_entries(&root), ["alpha", GENERATED]);
    assert_eq!(fs::read_dir(root.join(GENERATED)).unwrap().count(), 0);
    assert_eq!(fs::read(fx.home.join(".claude.json")).unwrap(), claude_json);
    assert!(!fx.file("cat-argv").exists());
}

#[test]
fn a_name_registered_while_the_prompt_is_open_refuses_the_start() {
    for bare in [false, true] {
        let fx = Home::new();
        let root = fx.root();
        let repo = fx.repo("projects/app");
        let claude_json = fs::read(fx.home.join(".claude.json")).unwrap();
        let args = if bare { vec![TASK] } else { vec![TASK, &repo] };

        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(root.join(GENERATED))
            .unwrap();

        let (shown, output) = answered_while_open(&mut fx.start_command(&args), "y\n", |shown| {
            assert!(shown.starts_with("Task directory: "), "{shown}");
            assert!(!shown.contains("\nTask: "), "{shown}");
            symlink(GENERATED, root.join(TASK)).unwrap();
        });

        assert!(
            shown.starts_with(&format!("Task directory: {}/{TASK}\n", root.display())),
            "{shown}"
        );
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        assert_eq!(
            text(&output.stderr),
            format!(
                "claude-task: {}/{TASK}: not a directory of this user\n",
                root.display()
            ),
            "{args:?}"
        );
        assert_eq!(root_entries(&root), [TASK, GENERATED], "{args:?}");
        assert_eq!(fs::read_dir(root.join(GENERATED)).unwrap().count(), 0);
        assert_eq!(fs::read(fx.home.join(".claude.json")).unwrap(), claude_json);
        assert!(!fx.file("cat-argv").exists());
    }
}

#[test]
fn start_refuses_a_dangling_name_or_one_whose_target_is_no_task_name() {
    let fx = Home::new();
    let root = fx.root();

    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(root.join("Upper"))
        .unwrap();
    symlink(GENERATED, root.join("ghost")).unwrap();
    symlink("Upper", root.join("upper")).unwrap();

    for (name, reason) in [
        ("ghost", "the link target is not a task directory"),
        ("upper", "the link target is not a task name"),
    ] {
        let output = fx.start(&[name], "y\n");

        assert_eq!(output.status.code(), Some(1), "{name}");
        assert_eq!(output.stdout, b"", "{name}");
        assert_eq!(
            text(&output.stderr),
            format!("claude-task: task \"{name}\": {reason}\n")
        );
    }
    assert_eq!(root_entries(&root), ["Upper", "ghost", "upper"]);
    assert!(!fx.file("cat-argv").exists());
}
