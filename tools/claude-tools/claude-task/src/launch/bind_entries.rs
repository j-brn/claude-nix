//! The bind entries of the loaded jail and job units, as `systemctl show` prints them.

use host_service::job;

/// The BindPaths entries of each unit, as systemd prints them:
/// `[-]source:destination[:rbind]`, unescaped.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Units {
    pub(super) jails: Vec<Vec<String>>,
    /// Each job's id with its entries; the unit of a job stays loaded after its command has ended.
    pub(super) jobs: Vec<(String, Vec<String>)>,
}

/// The units in `systemctl show -p Id -p BindPaths` output. `None` unless every unit is one block
/// of an `Id=` line with the name of a jail's unit, `claude-jail-<digits>.service`, or of a job's
/// and a `BindPaths=` line, in either order, blocks apart by one blank line and no Id twice.
pub(super) fn bind_entries(output: &str) -> Option<Units> {
    // systemd prints bind paths unescaped, so a path holding a newline can forge lines; any
    // output not of this shape is refused as a whole.
    if output.is_empty() {
        return Some(Units::default());
    }

    let mut ids = Vec::new();
    let mut units = Units::default();

    for block in output.split("\n\n") {
        let (mut id, mut binds) = (None, None);

        for line in block.split_terminator('\n') {
            if let Some(value) = line.strip_prefix("BindPaths=") {
                if binds.replace(value).is_some() {
                    return None;
                }
            } else if let Some(unit) = line.strip_prefix("Id=")
                && (is_jail(unit) || job::unit_id(unit).is_some())
                && id.replace(unit).is_none()
                && !ids.contains(&unit)
            {
                ids.push(unit);
            } else {
                return None;
            }
        }

        let binds = binds?.split_ascii_whitespace().map(String::from).collect();

        match job::unit_id(id?) {
            Some(job) => units.jobs.push((job.into(), binds)),
            None => units.jails.push(binds),
        }
    }

    Some(units)
}

fn is_jail(unit: &str) -> bool {
    unit.strip_prefix("claude-jail-")
        .and_then(|rest| rest.strip_suffix(".service"))
        .is_some_and(|pid| !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit()))
}

/// Whether a unit counts as a session: every entry is whole and one binds a directory for which
/// `is_session_out` holds onto itself.
pub(super) fn binds_a_session(
    unit: &[impl AsRef<str>],
    is_session_out: impl Fn(&str) -> bool,
) -> bool {
    unit.iter().all(|entry| whole(entry.as_ref()).is_some())
        && unit.iter().any(|entry| {
            whole(entry.as_ref())
                .is_some_and(|(source, target)| source == target && is_session_out(source))
        })
}

/// Whether any entry of a unit has `dir` as its source, whole or not.
pub(super) fn binds(unit: &[impl AsRef<str>], dir: &str) -> bool {
    unit.iter().any(|entry| bind_source(entry.as_ref()) == dir)
}

// A path split at a space or colon leaves an entry that is not whole, so only a whole entry
// `[-]/source:/target[:rbind]` names its paths.
fn whole(entry: &str) -> Option<(&str, &str)> {
    let entry = entry.strip_prefix('-').unwrap_or(entry);

    entry
        .strip_suffix(":rbind")
        .unwrap_or(entry)
        .split_once(':')
        .filter(|(source, target)| {
            source.starts_with('/') && target.starts_with('/') && !target.contains(':')
        })
}

/// The source of a BindPaths entry.
pub(super) fn bind_source(entry: &str) -> &str {
    let source = entry.split(':').next().unwrap_or(entry);

    // systemd marks a bind whose source may be missing with a leading `-`.
    source.strip_prefix('-').unwrap_or(source)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn bind_entries_groups_by_unit_in_either_property_order() {
        let output = "BindPaths=/c/a:/c/a:rbind\n\
                      Id=claude-jail-1.service\n\
                      \n\
                      Id=claude-jail-20.service\n\
                      BindPaths=-/c/b:/c/b:rbind /t.out/b:/t.out/b\n\
                      \n\
                      BindPaths=\n\
                      Id=claude-jail-3.service\n\
                      \n\
                      Id=claude-jail-4.service\n\
                      BindPaths=/c/d:/work\n\
                      \n\
                      BindPaths=/c/e:/c/e:rbind\n\
                      Id=claude-job-1766620800-42.service\n";
        let Units { jails, jobs } = bind_entries(output).unwrap();

        assert_eq!(
            jails,
            [
                vec!["/c/a:/c/a:rbind"],
                vec!["-/c/b:/c/b:rbind", "/t.out/b:/t.out/b"],
                vec![],
                vec!["/c/d:/work"]
            ]
        );
        assert_eq!(
            jails
                .iter()
                .map(|unit| unit.iter().map(|entry| bind_source(entry)).collect())
                .collect::<Vec<Vec<_>>>(),
            [vec!["/c/a"], vec!["/c/b", "/t.out/b"], vec![], vec!["/c/d"]]
        );
        assert_eq!(
            jobs,
            [("1766620800-42".into(), vec!["/c/e:/c/e:rbind".into()])]
        );
        assert_eq!(bind_entries(""), Some(Units::default()));
    }

    #[test]
    fn bind_entries_refuses_output_out_of_shape() {
        let unit = "Id=claude-jail-1.service\nBindPaths=/c/a:/c/a\n";

        for output in [
            &format!("{unit}stray\n"),
            &format!("{unit}\nstray\n"),
            &format!("{unit}BindPaths=/c/b:/c/b\n"),
            &format!("{unit}\nBindPaths=/c/b:/c/b\n"),
            &format!("{unit}\nId=claude-jail-2.service\n"),
            &format!("{unit}\n{unit}"),
            &format!("{unit}Id=claude-jail-2.service\n"),
            &format!("\n{unit}"),
            &format!("{unit}\n\n{unit}"),
            &format!("{unit}\n\n"),
            "Id=claude-jail-7.service:/x\nBindPaths=\n",
            "Id=claude-jail-.service\nBindPaths=\n",
            "Id=claude-jail-x.service\nBindPaths=\n",
            "Id=claude-jail-1.scope\nBindPaths=\n",
            "Id=claude-net-1.service\nBindPaths=\n",
            "Id=claude-job-1.service\nBindPaths=\n",
            "Id=claude-job-1-x.service\nBindPaths=\n",
            "Id=claude-job-1-2-3.service\nBindPaths=\n",
            "Id=claude-job-1-2.scope\nBindPaths=\n",
            "Id=claude-job-1-2.service\n",
            "Id=claude-job-1-2.service\nBindPaths=\n\nId=claude-job-1-2.service\nBindPaths=\n",
            "claude-job-1-2.service\nBindPaths=\n",
            "Id=claude-jail-1.service\r\nBindPaths=\n",
            "Id=claude-jail-1.service \nBindPaths=\n",
            " Id=claude-jail-1.service\nBindPaths=\n",
            "\n",
        ] {
            assert_eq!(bind_entries(output), None, "{output:?}");
        }
    }

    #[test]
    fn only_one_absolute_source_and_target_is_whole() {
        for (entry, paths) in [
            ("/a:/a", Some(("/a", "/a"))),
            ("/a:/a:rbind", Some(("/a", "/a"))),
            ("-/a:/b", Some(("/a", "/b"))),
            ("-/a:/b:rbind", Some(("/a", "/b"))),
            ("/a:/a/b:rbind", Some(("/a", "/a/b"))),
            ("/a", None),
            ("/a:/b:/c", None),
            ("x:/a", None),
            ("x:x", None),
            ("/a:x", None),
            ("/a:/b:/c:rbind", None),
            ("/a:/a:rbind:x", None),
            ("/a:/a:norbind", None),
            ("/a:rbind", None),
            ("/a:rbind:/a:rbind", None),
            ("--/a:/b", None),
            ("--/a:/a", None),
            (":/a", None),
            ("", None),
        ] {
            assert_eq!(whole(entry), paths, "{entry}");
        }
    }

    #[test]
    fn a_unit_binds_a_directory_that_any_entry_has_as_its_source() {
        let out = "/t.out/app";
        let session_out = |dir: &str| dir.starts_with("/t.out/");

        for binds_paths in [
            format!("/c/x {out}:{out}"),
            format!("{out}:/elsewhere"),
            format!("-{out}:{out}:rbind"),
        ] {
            let output = format!("Id=claude-jail-1.service\nBindPaths={binds_paths}\n");
            let jails = bind_entries(&output).unwrap().jails;

            assert!(binds(&jails[0], out), "{binds_paths}");
            assert_eq!(
                binds_a_session(&jails[0], session_out),
                binds_paths.starts_with('-'),
                "{binds_paths}"
            );
        }
        for entry in [
            format!("{out}+api:{out}+api"),
            format!("{out}/sub:{out}/sub"),
            format!("/c/x:{out}"),
            format!("--{out}:{out}"),
        ] {
            assert!(!binds(&[&entry], out), "{entry}");
        }
    }

    #[test]
    fn a_path_with_whitespace_colons_or_newlines_never_exempts_its_unit() {
        let (repo, out) = ("/c/app", "/c/demo.out/app+api");
        let root = format!("{repo}/sub:{repo}/sub:rbind");
        let worktree = format!("{repo}/sub/.git/worktrees/x");
        // A jail in a worktree also binds the main repository, a whole entry; every other forged
        // path is the bound repository itself.
        let cases = [
            (format!("{repo}/x {out}:{out}"), None),
            (format!("{repo}/a:/b {out}:{out}"), None),
            (format!("{repo}/x\nBindPaths={out}"), None),
            (format!("{repo}/x\nBindPaths={out}:{out}"), None),
            (
                format!("{repo}/a:/b {out}:{out}\n\nId=claude-jail-9.service\nBindPaths=/z"),
                None,
            ),
            (
                format!("{repo}/x\n\nId=claude-job-9-1.service\nBindPaths=/z"),
                None,
            ),
            (format!("{repo}/x:rbind"), None),
            (format!("{repo}/x "), None),
            (format!("{worktree} {out}:{out}"), Some(&root)),
            (format!("{worktree}\nId=claude-jail-9.service"), Some(&root)),
        ];
        let other = "Id=claude-jail-1.service\nBindPaths=/h/.claude:/h/.claude:rbind\n";
        let mut parsed = std::collections::HashSet::new();

        for (path, root) in &cases {
            let clean: Vec<String> = root
                .iter()
                .map(|root| root.to_string())
                .chain([
                    "/h/.cache/claude-jail:/h/.cache:rbind".into(),
                    "/h/.claude:/h/.claude:rbind".into(),
                ])
                .collect();

            for entry in [format!("{path}:{path}:rbind"), format!("{path}:{path}")] {
                for at in 0..=clean.len() {
                    let mut binds = clean.clone();

                    binds.insert(at, entry.clone());

                    let binds = binds.join(" ");

                    for unit in [
                        format!("Id=claude-jail-5.service\nBindPaths={binds}\n"),
                        format!("BindPaths={binds}\nId=claude-jail-5.service\n"),
                    ] {
                        let output = format!("{other}\n{unit}");
                        let units = bind_entries(&output);

                        assert_eq!(units.is_none(), path.contains('\n'), "{output:?}");

                        let Some(units) = units else {
                            continue;
                        };

                        parsed.insert(path.as_str());
                        assert!(
                            units.jails.iter().any(|unit| {
                                let exempt =
                                    binds_a_session(unit, |dir| dir.starts_with("/c/demo.out/"));

                                !exempt
                                    && unit.iter().any(|entry| {
                                        Path::new(bind_source(entry)).starts_with(repo)
                                    })
                            }),
                            "{output:?}"
                        );
                    }
                }
            }
        }

        for path in [
            format!("{repo}/x {out}:{out}"),
            format!("{repo}/a:/b {out}:{out}"),
            format!("{worktree} {out}:{out}"),
            format!("{repo}/x "),
        ] {
            assert!(parsed.contains(path.as_str()), "{path:?}");
        }
    }
}
