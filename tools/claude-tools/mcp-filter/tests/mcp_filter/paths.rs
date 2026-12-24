use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};

use nix::unistd::Uid;
use serde_json::json;

use crate::fixture::Fixture;

#[test]
fn refused_paths() {
    let f = Fixture::start();
    let base = &f.base;
    let refused = [
        json!(format!("{base}/outside/secret")),
        json!(format!("{}/other/x", f.root)),
        json!("../other/x"),
        json!("src/../../other/x"),
        json!("src\\main.rs"),
        json!("file:///etc/passwd"),
        json!("jar:///x.jar!/a"),
        json!("lib.jar!/a"),
        json!("~/.ssh/id_ed25519"),
        json!("$USER_HOME$/.ssh/id_ed25519"),
        json!("src/main.rs\0"),
        json!("leak"),
        json!("leakdir/secret"),
        json!("up/x"),
        json!("src/new.rs"),
        json!("x".repeat(5000)),
        json!(""),
        json!(42),
        json!(null),
        json!(["src/main.rs"]),
    ];

    for path in refused {
        f.assert_refused(
            "get_symbol_info",
            json!({"projectPath": f.proj, "filePath": path, "line": 1, "column": 1}),
        );
    }
}

#[test]
fn unreadable_parent_hiding_symlink_refused() {
    if Uid::effective().is_root() {
        eprintln!("skip: root ignores directory permissions");
        return;
    }

    let f = Fixture::start();
    let locked = format!("{}/locked", f.proj);

    fs::create_dir(&locked).unwrap();
    symlink(
        format!("{}/outside/secret", f.base),
        format!("{locked}/leak"),
    )
    .unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    f.assert_refused(
        "get_symbol_info",
        json!({"projectPath": f.proj, "filePath": "locked/leak", "line": 1, "column": 1}),
    );
}

#[test]
fn allowed_paths_forwarded_resolved() {
    let f = Fixture::start();
    let project = &f.proj;
    let main = format!("{project}/src/main.rs");

    for path in [
        "src/main.rs",
        "inner/main.rs",
        "inner_file",
        &main,
        "./src//main.rs",
    ] {
        let arguments = f.forwarded_arguments(
            "get_symbol_info",
            json!({"projectPath": project, "filePath": path, "line": 1, "column": 1}),
        );

        assert_eq!(arguments["filePath"], main, "{path}");
    }

    let src = format!("{project}/src");
    let arguments = f.forwarded_arguments(
        "get_symbol_info",
        json!({"projectPath": src, "filePath": "main.rs", "line": 1, "column": 1}),
    );

    assert_eq!(arguments["projectPath"], src);
    assert_eq!(arguments["filePath"], main);
    f.assert_refused(
        "get_symbol_info",
        json!({"projectPath": src, "filePath": format!("{project}/README"), "line": 1, "column": 1}),
    );
}

#[test]
fn project_path_refusals() {
    let f = Fixture::start();
    let (root, base) = (&f.root, &f.base);
    let refused = [
        None,
        Some(json!(42)),
        Some(json!("")),
        Some(json!(format!("{base}/outside"))),
        Some(json!(base)),
        Some(json!(root)),
        Some(json!(format!("{root}/"))),
        Some(json!(format!("{base}/codex/proj"))),
        Some(json!(format!("{root}/projlink"))),
        Some(json!(format!("{root}/sub/x"))),
        Some(json!(format!("{root}/proj/../other"))),
        Some(json!("code/proj")),
        Some(json!(format!("/{root}/proj"))),
        Some(json!(format!("{root}/proj$"))),
        Some(json!("~/Code/proj")),
    ];

    for project in refused {
        let arguments = project.map_or(json!({}), |p| json!({"projectPath": p}));

        f.assert_refused("get_project_modules", arguments);
    }

    assert_eq!(
        f.forwarded_arguments(
            "get_project_modules",
            json!({"projectPath": format!("{root}/other")})
        ),
        json!({"projectPath": format!("{root}/other")})
    );
}

#[test]
fn globs() {
    let f = Fixture::start();
    let refused = [
        json!(["/etc/**"]),
        json!(["!/etc/**"]),
        json!(["../**"]),
        json!(["src/{..,x}/**"]),
        json!(["~/**"]),
        json!(["!~/**"]),
        json!(["a:b"]),
        json!(["$X$/**"]),
        json!("src/**"),
        json!([1]),
        json!([""]),
    ];

    for paths in refused {
        f.assert_refused(
            "search_symbol",
            json!({"projectPath": f.proj, "q": "a", "paths": paths}),
        );
    }
}
