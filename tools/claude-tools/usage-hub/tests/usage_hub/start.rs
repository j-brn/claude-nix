use std::path::Path;

use crate::fixture::{command, token_hash};

#[test]
fn bad_token_hashes_stop_the_start() {
    let one = token_hash("one");
    let same_hash = one.replace("one=", "two=");
    let same_machine = token_hash("two").replace("two=", "one=");
    let upper = one.to_uppercase().replace("ONE=", "one=");

    for (hashes, reason) in [
        (vec![], "--token-hash"),
        (
            vec![one.as_str(), &same_hash],
            "the machines one and two have the same token hash",
        ),
        (
            vec![one.as_str(), &same_machine],
            "the machine one has two token hashes",
        ),
        (vec![one.as_str(), "two=plain"], "token hash 2: "),
        (vec![upper.as_str()], "token hash 1: "),
        (vec!["plain"], "token hash 1: no `=`"),
        (vec!["limits=x"], "token hash 1: "),
    ] {
        let mut command = command(Path::new("/nonexistent"));

        for hash in &hashes {
            command.args(["--token-hash", hash]);
        }

        let output = command.output().unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();

        assert!(!output.status.success(), "{hashes:?}");
        assert!(stderr.contains(reason), "{stderr}");
        assert!(!stderr.contains("plain"), "{stderr}");
    }
}
