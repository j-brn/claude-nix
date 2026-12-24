//! The NVIDIA device nodes of a launch, which `CLAUDE_GPU` turns on.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::{env, fs};

use host_service::task;

use crate::exit::fatal;

/// The device nodes the jail gets, none while the GPU is off.
pub(crate) fn gpu_nodes() -> Vec<PathBuf> {
    let gpu = env::var_os(task::ENV_GPU).unwrap_or_default();

    requested(&gpu, Path::new("/dev")).unwrap_or_else(|e| fatal(&e))
}

fn requested(gpu: &OsStr, dev: &Path) -> Result<Vec<PathBuf>, String> {
    match gpu.to_str() {
        Some("" | "0") => Ok(Vec::new()),
        Some("1") => nodes(dev),
        _ => Err("CLAUDE_GPU must be 0, 1 or unset.".into()),
    }
}

// The jail runs with NoNewPrivileges, so CUDA cannot create a missing node in there later.
fn nodes(dev: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = fs::read_dir(dev).map_err(|e| format!("cannot list {}: {e}.", dev.display()))?;
    let mut gpus: Vec<PathBuf> = entries
        .flatten()
        .filter(|entry| is_gpu(&entry.file_name()))
        .map(|entry| entry.path())
        .collect();
    let mut nodes = vec![dev.join("nvidiactl"), dev.join("nvidia-uvm")];
    let mut missing: Vec<String> = nodes
        .iter()
        .filter(|node| !node.exists())
        .map(|node| node.display().to_string())
        .collect();

    if gpus.is_empty() {
        missing.push(dev.join("nvidia<number>").display().to_string());
    }

    if !missing.is_empty() {
        return Err(format!(
            "CLAUDE_GPU=1 needs device nodes this host does not have: {}; load the nvidia and \
             nvidia_uvm kernel modules, or unset CLAUDE_GPU.",
            missing.join(", ")
        ));
    }

    gpus.sort();
    nodes.extend(gpus);

    Ok(nodes)
}

fn is_gpu(name: &OsStr) -> bool {
    name.as_encoded_bytes()
        .strip_prefix(b"nvidia")
        .is_some_and(|number| !number.is_empty() && number.iter().all(u8::is_ascii_digit))
}

#[cfg(test)]
mod tests {
    use test_support::unique;

    use super::*;

    /// Runs `check` with a device directory that holds `names`.
    fn with_dev<T>(names: &[&str], check: impl FnOnce(&Path) -> T) -> T {
        let dev = env::temp_dir().join(unique("claude-jail-gpu"));

        fs::create_dir_all(&dev).unwrap();

        for name in names {
            fs::write(dev.join(name), "").unwrap();
        }

        let checked = check(&dev);

        fs::remove_dir_all(&dev).unwrap();

        checked
    }

    #[test]
    fn on_takes_the_control_the_memory_and_every_numbered_node() {
        let names = [
            "nvidia1",
            "nvidia0",
            "nvidiactl",
            "nvidia-uvm",
            "nvidia-uvm-tools",
            "nvidia-modeset",
            "nvidia0a",
            "nvidia",
            "null",
        ];
        let (nodes, expected) = with_dev(&names, |dev| {
            (
                requested(OsStr::new("1"), dev),
                ["nvidiactl", "nvidia-uvm", "nvidia0", "nvidia1"].map(|name| dev.join(name)),
            )
        });

        assert_eq!(nodes, Ok(expected.to_vec()));
    }

    #[test]
    fn off_needs_no_device_node() {
        for gpu in ["", "0"] {
            assert_eq!(
                requested(OsStr::new(gpu), Path::new("/nonexistent")),
                Ok(vec![]),
                "{gpu:?}"
            );
        }
    }

    #[test]
    fn refuses_any_other_value() {
        for gpu in ["on", "2", "01", " 1"] {
            assert_eq!(
                requested(OsStr::new(gpu), Path::new("/nonexistent")),
                Err("CLAUDE_GPU must be 0, 1 or unset.".into()),
                "{gpu:?}"
            );
        }
    }

    #[test]
    fn names_each_missing_kind_of_node() {
        let cases: [(&[&str], &[&str]); 4] = [
            (&["nvidia-uvm", "nvidia0"], &["nvidiactl"]),
            (&["nvidiactl", "nvidia0"], &["nvidia-uvm"]),
            (&["nvidiactl", "nvidia-uvm"], &["nvidia<number>"]),
            (&[], &["nvidiactl", "nvidia-uvm", "nvidia<number>"]),
        ];

        for (names, missing) in cases {
            let (nodes, missing) = with_dev(names, |dev| {
                (
                    requested(OsStr::new("1"), dev),
                    missing
                        .iter()
                        .map(|name| dev.join(name).display().to_string())
                        .collect::<Vec<_>>()
                        .join(", "),
                )
            });

            assert_eq!(
                nodes,
                Err(format!(
                    "CLAUDE_GPU=1 needs device nodes this host does not have: {missing}; load \
                     the nvidia and nvidia_uvm kernel modules, or unset CLAUDE_GPU."
                ))
            );
        }
    }
}
