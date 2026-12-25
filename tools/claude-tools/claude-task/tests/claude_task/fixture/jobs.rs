//! Jobs as the host records them, and what the fake systemctl says about their units.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use host_service::job::{LOG, RECORD, Record, dir, unit};

/// Records a job with an empty log below `home` and returns the log.
pub(crate) fn add_job(home: &Path, id: &str, name: &str, root: &str, gpu: bool) -> PathBuf {
    let dir = dir(home, id);
    let record = Record {
        id: id.into(),
        name: name.into(),
        root: root.into(),
        dev: 1,
        ino: 2,
        git: true,
        cwd: root.into(),
        cmd: "python train.py".into(),
        reason: "train the model".into(),
        gpu,
        started: id.split_once('-').unwrap().0.parse().unwrap(),
    };

    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(RECORD), serde_json::to_vec(&record).unwrap()).unwrap();
    fs::set_permissions(dir.join(RECORD), fs::Permissions::from_mode(0o600)).unwrap();
    fs::write(dir.join(LOG), "").unwrap();

    dir.join(LOG)
}

/// Makes the fake systemctl, whose files are in `base`, show the unit of job `id` in `state`: its
/// ActiveState, SubState, ExecMainCode and ExecMainStatus. A unit without a state is not loaded.
pub(crate) fn set_job_state(base: &Path, id: &str, state: &str) {
    let tmp = base.join("job-state.tmp");

    // Renamed, since a systemctl that runs meanwhile would read an empty file.
    fs::write(&tmp, state).unwrap();
    fs::rename(tmp, base.join(unit(id))).unwrap();
}

/// The unit of job `id` as `systemctl show` prints it with its bind paths.
pub(crate) fn job_unit(id: &str, repo: &str) -> String {
    format!(
        "Id={}\nBindPaths={repo}:{repo}:rbind /h/.cache/claude-jail:/h/.cache:rbind\n",
        unit(id)
    )
}
