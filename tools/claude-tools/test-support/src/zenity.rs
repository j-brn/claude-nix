//! The fake zenity.

use std::fs;
use std::path::{Path, PathBuf};

use crate::executable::{bash, install_executable};
use crate::wait::{WAIT, wait_until};

const FAKE_ZENITY: &str = r#"#!@bash@
printf '%s\0' "$@" > '@base@/args'
cells=() columns=0 separator='|' checklist=
for arg; do
  case $arg in
    --text=*) printf '%s\0' "${arg#--text=}" >> '@base@/prompts' ;;
    --column=*) columns=$((columns + 1)) ;;
    --separator=*) separator=${arg#*=} ;;
    --checklist) checklist=1 ;;
    -*) ;;
    *) cells+=("$arg") ;;
  esac
done
if [[ -e '@base@/hook' ]]; then source '@base@/hook'; fi
answer=$(< '@base@/answer')
if [[ $checklist && $answer == [05] ]]; then
  if [[ -e '@base@/selection' ]]; then
    cat '@base@/selection'
  else
    picked=()
    for ((i = 0; columns && i < ${#cells[@]}; i += columns)); do
      if [[ ${cells[i]} == TRUE ]]; then picked+=("${cells[i + 1]}"); fi
    done
    if ((${#picked[@]})); then (IFS=$separator; printf '%s\n' "${picked[*]}"); fi
  fi
fi
exit "$answer"
"#;

/// A fake zenity script in a test directory, driven through files beside it.
pub struct Zenity {
    base: PathBuf,
}

impl Zenity {
    /// Writes the script as `zenity` in `base` and an answer file saying yes.
    pub fn install(base: &Path) -> Self {
        let script = FAKE_ZENITY
            .replace("@bash@", &bash().to_string_lossy())
            .replace("@base@", &base.to_string_lossy());
        let zenity = base.join("zenity");

        install_executable(&zenity, &script);
        fs::write(base.join("answer"), "0").unwrap();

        Self {
            base: base.to_path_buf(),
        }
    }

    /// Path of the script to pass as `--zenity`.
    pub fn path(&self) -> PathBuf {
        self.base.join("zenity")
    }

    /// Writes `content` to the file `name` beside the script, such as `answer`, `release`
    /// or `selection`, which replaces what a checklist answered with 0 or 5 prints.
    pub fn set(&self, name: &str, content: &str) {
        fs::write(self.base.join(name), content).unwrap();
    }

    /// Makes the script announce itself and wait until the test sets `release`.
    pub fn hold_prompt(&self) {
        let base = self.base.display();

        self.set(
            "hook",
            &format!(
                "touch '{base}/entered'; while [[ ! -e '{base}/release' ]]; do sleep 0.05; done\n"
            ),
        );
    }

    /// Makes the script click the extra button like zenity: print its label and exit 1,
    /// or just exit 1 when the dialog offers none.
    pub fn click_extra_button(&self) {
        self.set(
            "hook",
            "for arg; do case $arg in --extra-button=*) printf '%s\\n' \"${arg#*=}\" ;; esac; done\n",
        );
        self.set("answer", "1");
    }

    /// Whether a held prompt started within [`WAIT`] seconds.
    pub fn entered(&self) -> bool {
        wait_until(|| self.base.join("entered").exists(), WAIT)
    }

    /// The texts the script was asked to show, in order.
    pub fn prompts(&self) -> Vec<String> {
        fs::read_to_string(self.base.join("prompts"))
            .unwrap_or_default()
            .split('\0')
            .filter(|text| !text.is_empty())
            .map(String::from)
            .collect()
    }

    /// The arguments of the latest run of the script.
    pub fn args(&self) -> Vec<String> {
        fs::read_to_string(self.base.join("args"))
            .unwrap_or_default()
            .split_terminator('\0')
            .map(String::from)
            .collect()
    }
}
