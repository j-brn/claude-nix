use std::fs;

use host_service::boottime;

use crate::fixture::{
    FINGERPRINT, Filter, HOSTBOUND, PUBLICKEY, SIGN_RESPONSE, UNIT, asks, git_login, git_signature,
    host_key, hostbound_login, key, login, prompt, sign, sshsig, string, with_push_grant,
};

const FAILURE: &[u8] = b"\x00\x00\x00\x01\x05";
const REFUSED_TYPES: [u8; 10] = [17, 18, 19, 20, 21, 22, 23, 25, 26, 27];
const HOST_FINGERPRINT: &str = "SHA256:RXm/ruZ0eTzRXKwi1AQEDynB0VgHQ2ac9KPSFdf/YnA";
const UNLISTED_FINGERPRINT: &str = "SHA256:baqJQcVDEweKmw1OiZxGooCG2MGxYtwsQQzzOstxmiA";
const RSA_FINGERPRINT: &str = "SHA256:hXqRoLv1TJPeCnYyX2qIbUAcjJ7EdVcHPsR6F3XM9B4";

fn session_bind(forwarding: &[u8]) -> Vec<u8> {
    [
        &[27][..],
        &string(b"session-bind@openssh.com"),
        &string(&host_key(1)),
        &string(&[0xcd; 32]),
        &string(b"signature"),
        forwarding,
    ]
    .concat()
}

fn rsa_host_key() -> Vec<u8> {
    [
        &string(b"ssh-rsa")[..],
        &string(&[1, 0, 1]),
        &string(&[0xab; 16]),
    ]
    .concat()
}

#[test]
fn git_signature_auto_passes_without_prompt() {
    let f = Filter::start("auto");

    f.assert_passes(&git_signature());
    assert!(f.zenity.prompts().is_empty());
    assert!(
        f.log
            .last_log(&format!("{UNIT} sshsig git {FINGERPRINT} auto"))
    );
}

#[test]
fn confirm_yes_and_no() {
    let f = Filter::start("confirm");

    f.assert_passes(&git_signature());

    let prompts = f.zenity.prompts();

    assert_eq!(prompts.len(), 1);
    assert_eq!(
        prompts[0],
        prompt(&[asks(), format!("{FINGERPRINT} for a git signature.")])
    );
    assert!(
        f.zenity.args().contains(&"--no-wrap".to_string()),
        "{:?}",
        f.zenity.args()
    );
    assert!(
        f.log
            .last_log(&format!("{UNIT} sshsig git {FINGERPRINT} allowed"))
    );
    f.zenity.set("answer", "1");
    f.assert_refused(&git_signature());
    assert_eq!(f.zenity.prompts().len(), 2);
    assert!(
        f.log
            .last_log(&format!("{UNIT} sshsig git {FINGERPRINT} denied"))
    );
}

#[test]
fn extra_button_passes_later_signatures_without_prompt() {
    let f = Filter::start("confirm");

    f.zenity.click_extra_button();
    f.assert_passes(&git_signature());
    assert!(
        f.log
            .last_log(&format!("{UNIT} sshsig git {FINGERPRINT} window-opened"))
    );
    f.assert_passes(&git_signature());
    assert_eq!(f.zenity.prompts().len(), 1);
    assert!(
        f.log
            .last_log(&format!("{UNIT} sshsig git {FINGERPRINT} window"))
    );
}

// GLib prints debug messages to stdout under G_MESSAGES_DEBUG; only the exact label is a click.
#[test]
fn other_zenity_output_is_no_click() {
    let f = Filter::start("confirm");

    f.zenity.set("answer", "1");
    for hook in [
        "echo 'Gtk-DEBUG: 12:00:00.000: Connecting to session manager'\n",
        "echo 'Gtk-DEBUG: 12:00:00.000: Connecting to session manager'; echo 'Allow for 30 min'\n",
    ] {
        f.zenity.set("hook", hook);
        f.assert_refused(&git_signature());
        assert!(
            f.log
                .last_log(&format!("{UNIT} sshsig git {FINGERPRINT} denied"))
        );
    }

    f.zenity.set("hook", "");
    f.zenity.set("answer", "0");
    f.assert_passes(&git_signature());
    assert_eq!(f.zenity.prompts().len(), 3);
    assert!(
        f.log
            .last_log(&format!("{UNIT} sshsig git {FINGERPRINT} allowed"))
    );
}

// The fake clicks the extra button only where the dialog offers one, so a login
// that gets no button is denied.
#[test]
fn login_after_extra_button_still_prompts() {
    let f = Filter::start("confirm");

    f.zenity.click_extra_button();
    f.assert_passes(&git_signature());
    f.assert_refused(&sign(&git_login(), b""));
    assert_eq!(f.zenity.prompts().len(), 2);
    assert!(
        f.log
            .last_log(&format!("{UNIT} login git {FINGERPRINT} denied"))
    );
}

#[test]
fn git_login_prompts_in_auto() {
    let f = Filter::start("auto");

    for method in [PUBLICKEY, HOSTBOUND] {
        f.assert_passes(&sign(&login(b"git", method, b""), b""));
    }

    let prompts = f.zenity.prompts();

    assert_eq!(prompts.len(), 2);
    assert_eq!(
        prompts[0],
        prompt(&[
            asks(),
            format!("{FINGERPRINT} to log in as user git"),
            "on an unknown host; this login does not name the host.".to_string(),
        ])
    );
    assert_eq!(
        prompts[1],
        prompt(&[
            asks(),
            format!("{FINGERPRINT} to log in as user git"),
            "on git.example.com, [git.example.com]:222, mirror.example.com (host key".to_string(),
            format!("{HOST_FINGERPRINT})."),
        ])
    );
    assert!(f.log.last_log(&format!(
        "{UNIT} login git@{HOST_FINGERPRINT} {FINGERPRINT} allowed"
    )));
}

#[test]
fn hostbound_login_names_listed_host() {
    let f = Filter::start("confirm");

    f.assert_passes(&sign(
        &hostbound_login(b"git", HOSTBOUND, &rsa_host_key(), b""),
        b"",
    ));
    assert_eq!(
        f.zenity.prompts(),
        [prompt(&[
            asks(),
            format!("{FINGERPRINT} to log in as user git"),
            "on rsa.example.com (host key".to_string(),
            format!("{RSA_FINGERPRINT})."),
        ])]
    );
    f.zenity.set("answer", "1");
    f.assert_refused(&sign(&login(b"git", HOSTBOUND, b""), b""));
    assert!(f.log.last_log(&format!(
        "{UNIT} login git@{HOST_FINGERPRINT} {FINGERPRINT} denied"
    )));
}

#[test]
fn hostbound_login_to_unlisted_host_refused_without_prompt() {
    for mode in ["confirm", "auto"] {
        let f = Filter::start(mode);

        for host in [host_key(2), key()] {
            f.assert_refused(&sign(&hostbound_login(b"git", HOSTBOUND, &host, b""), b""));
        }

        assert!(f.zenity.prompts().is_empty());
        assert!(f.log.logged(&format!(
            "{UNIT} login git@{UNLISTED_FINGERPRINT} {FINGERPRINT} refused"
        )));
        assert!(f.log.last_log(&format!(
            "{UNIT} login git@{FINGERPRINT} {FINGERPRINT} refused"
        )));
    }
}

#[test]
fn other_login_user_refused_without_prompt() {
    for mode in ["confirm", "auto"] {
        let f = Filter::start(mode);

        for (user, logged) in [
            (&b"root"[..], "root"),
            (b"some.user", "some.user"),
            (b"git ", r"git\x20"),
            (b"ro<ot", r"ro\x3cot"),
            (b"root\n", r"root\x0a"),
        ] {
            f.assert_refused(&sign(&login(user, PUBLICKEY, b""), b""));
            assert!(
                f.log
                    .last_log(&format!("{UNIT} login {logged} {FINGERPRINT} refused"))
            );
        }

        assert!(f.zenity.prompts().is_empty());
    }
}

// The test process is not in the unit's cgroup.
#[test]
fn hostbound_login_as_another_user_from_outside_the_unit_refused_without_prompt() {
    for mode in ["confirm", "auto"] {
        let f = Filter::start(mode);

        f.assert_refused(&sign(&login(b"root", HOSTBOUND, b""), b""));
        assert!(f.zenity.prompts().is_empty());
        assert!(f.log.last_log(&format!(
            "{UNIT} login root@{HOST_FINGERPRINT} {FINGERPRINT} refused"
        )));
    }
}

#[test]
fn other_namespace_refused() {
    for mode in ["confirm", "auto"] {
        let f = Filter::start(mode);

        for namespace in [&b"file"[..], b"gitx", b""] {
            f.assert_refused(&sign(&sshsig(namespace), b""));
        }

        assert!(f.zenity.prompts().is_empty());
        assert!(
            f.log
                .last_log(&format!("{UNIT} sshsig - {FINGERPRINT} refused"))
        );
    }
}

#[test]
fn unknown_data_refused() {
    let f = Filter::start("auto");
    let signature = sshsig(b"git");
    let mut wrong_type = git_login();
    let userauth = wrong_type.iter().position(|&b| b == 50).unwrap();

    wrong_type[userauth] = 51;

    for data in [
        Vec::new(),
        b"hello".to_vec(),
        [&signature[..], b"x"].concat(),
        signature[..signature.len() - 1].to_vec(),
        login(b"git", PUBLICKEY, b"x"),
        login(b"git", HOSTBOUND, b"x"),
        {
            let mut truncated = login(b"git", HOSTBOUND, b"");

            truncated.pop();
            truncated
        },
        login(b"git", b"password", b""),
        git_login()[..git_login().len() - 1].to_vec(),
        wrong_type,
    ] {
        f.assert_refused(&sign(&data, b""));
    }

    assert!(f.zenity.prompts().is_empty());
    assert!(
        f.log
            .last_log(&format!("{UNIT} unknown - {FINGERPRINT} refused"))
    );
}

#[test]
fn other_message_types_refused() {
    let f = Filter::start("auto");

    for kind in REFUSED_TYPES {
        f.assert_refused(&[&[kind][..], &session_bind(&[0])[1..]].concat());
        f.assert_refused(&[kind]);
        f.assert_refused(&[&[kind][..], &git_signature()[1..]].concat());
    }

    assert!(f.zenity.prompts().is_empty());
    assert!(f.log.last_log(&format!("{UNIT} type-27 - - refused")));
}

// A remote host reaches the agent through the jail's own ssh once it is forwarded.
#[test]
fn forwarded_connection_closed_before_it_can_sign() {
    let f = Filter::start("auto");
    let malformed = session_bind(&[]);

    for bind in [
        session_bind(&[1]),
        session_bind(&[2]),
        malformed[..malformed.len() - 1].to_vec(),
        malformed,
    ] {
        let raw = [string(&bind), string(&git_signature())].concat();

        assert_eq!(f.exchange(&raw), FAILURE, "{bind:?}");
        assert!(f.log.last_log(&format!("{UNIT} forwarded - - refused")));
    }

    assert!(f.take_seen().is_empty());
}

#[test]
fn connection_bound_without_forwarding_can_still_sign() {
    let f = Filter::start("auto");

    // A later OpenSSH may append a field.
    for bind in [session_bind(&[0]), session_bind(&[0, 1])] {
        let raw = [string(&bind), string(&git_signature())].concat();
        let reply = f.exchange(&raw);

        assert_eq!(reply[..FAILURE.len()], *FAILURE);
        assert_eq!(reply[FAILURE.len() + 4], SIGN_RESPONSE);
        assert_eq!(f.take_seen(), [git_signature()]);
        assert!(f.log.logged(&format!("{UNIT} type-27 - - refused")));
    }
}

#[test]
fn malformed_input_refused() {
    let f = Filter::start("auto");
    let truncated = string(&git_signature());

    assert_eq!(
        f.exchange(&[&((256u32 << 10) + 1).to_be_bytes()[..], &[0; 16]].concat()),
        FAILURE
    );
    assert!(f.log.last_log(&format!("{UNIT} length 262145 - refused")));
    assert_eq!(f.exchange(&0u32.to_be_bytes()), FAILURE);
    assert_eq!(f.exchange(&truncated[..truncated.len() - 3]), b"");
    assert!(f.log.last_log(&format!("{UNIT} truncated - - refused")));
    f.assert_refused(&sign(&sshsig(b"git"), b"x"));
    f.assert_refused(&git_signature()[..git_signature().len() - 1]);
    assert!(f.log.last_log(&format!("{UNIT} malformed - - refused")));
    f.assert_refused(&[&[13][..], &(1u32 << 20).to_be_bytes()].concat());
    f.assert_refused(&[11, 0]);
    assert!(f.zenity.prompts().is_empty());
}

#[test]
fn logins_are_refused_without_a_prompt_under_any_grant_but_an_attended_one() {
    let mut file = None;
    let f = Filter::spawn("confirm", "/repo", None, |command, _, sockets| {
        file = Some(with_push_grant(command, sockets));
    });
    let file = file.unwrap();

    f.assert_passes(&sign(&git_login(), b""));
    assert_eq!(f.zenity.prompts().len(), 1);

    let live = format!(
        "{} away\ngit.example.com o/r.git main 1\n",
        boottime().as_secs() + 600
    );

    // Expired, empty, malformed and unreadable ones and those without a mode count too.
    for grant in [
        Some(&*live),
        Some("1 away\n"),
        Some("1\n"),
        Some(""),
        Some("\u{e9}"),
        None,
    ] {
        match grant {
            Some(text) => fs::write(&file, text).unwrap(),
            None => {
                fs::remove_file(&file).unwrap();
                fs::create_dir(&file).unwrap();
            }
        }

        f.assert_refused(&sign(&git_login(), b""));
        f.assert_refused(&sign(&login(b"root", HOSTBOUND, b""), b""));
        assert!(f.log.last_log(&format!(
            "{UNIT} login root@{HOST_FINGERPRINT} {FINGERPRINT} away"
        )));
    }

    assert_eq!(f.zenity.prompts().len(), 1);
    f.assert_passes(&[11]);
    f.assert_passes(&git_signature());
    assert_eq!(f.zenity.prompts().len(), 2);

    fs::remove_dir(&file).unwrap();
    f.assert_passes(&sign(&git_login(), b""));
    assert_eq!(f.zenity.prompts().len(), 3);

    // An expired one still asks.
    for (grant, prompts) in [(&*live.replace("away", "attended"), 4), ("1 attended\n", 5)] {
        fs::write(&file, grant).unwrap();
        f.assert_passes(&sign(&git_login(), b""));
        assert_eq!(f.zenity.prompts().len(), prompts);
    }
}
