//! The seccomp filter for the ways around Landlock's TCP rules: other protocols that reach a TCP
//! listener, TCP Fast Open, and `io_uring`, whose sockets no filter on `socket` sees.

use std::{io, mem};

use libc::{c_int, seccomp_data, sock_filter, sock_fprog};

const AUDIT_ARCH_X86_64: u32 = 0xc000_003e;
const X32_SYSCALL_BIT: u32 = 0x4000_0000;

type Code = Vec<sock_filter>;

fn statement(code: u32, k: u32) -> Code {
    vec![sock_filter {
        code: code as u16,
        jt: 0,
        jf: 0,
        k,
    }]
}

fn load(offset: usize) -> Code {
    statement(libc::BPF_LD | libc::BPF_W | libc::BPF_ABS, offset as u32)
}

/// Loads the low half of an argument, since the kernel takes the compared ones as `int`.
fn load_arg(index: usize) -> Code {
    load(mem::offset_of!(seccomp_data, args) + index * mem::size_of::<u64>())
}

fn mask(bits: c_int) -> Code {
    statement(libc::BPF_ALU | libc::BPF_AND | libc::BPF_K, bits as u32)
}

fn ret(action: u32) -> Code {
    statement(libc::BPF_RET | libc::BPF_K, action)
}

fn refuse(errno: c_int) -> Code {
    ret(libc::SECCOMP_RET_ERRNO | errno as u32)
}

/// Runs `body` when `test` holds for the loaded value and one of `values`, else skips it.
fn when<V: Copy + Into<i64>>(test: u32, values: &[V], body: &[sock_filter]) -> Code {
    let distance = |length: usize| u8::try_from(length).expect("the filter is short");
    let mut code = Code::new();

    for (index, &value) in values.iter().enumerate() {
        let values_left = values.len() - index - 1;

        code.push(sock_filter {
            code: (libc::BPF_JMP | test | libc::BPF_K) as u16,
            jt: distance(values_left),
            jf: distance(if values_left == 0 { body.len() } else { 0 }),
            k: value.into() as u32,
        });
    }
    code.extend(body);

    code
}

fn equals<V: Copy + Into<i64>>(values: &[V], body: &[sock_filter]) -> Code {
    when(libc::BPF_JEQ, values, body)
}

fn has_bit<V: Copy + Into<i64>>(bit: V, body: &[sock_filter]) -> Code {
    when(libc::BPF_JSET, &[bit], body)
}

fn socket_rules() -> Code {
    let allow = ret(libc::SECCOMP_RET_ALLOW);
    let only_protocol = |protocol| {
        [
            load_arg(2),
            equals(&[0, protocol], &allow),
            refuse(libc::EPROTONOSUPPORT),
        ]
        .concat()
    };
    let internet = [
        load_arg(1),
        mask(!(libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK)),
        equals(&[libc::SOCK_STREAM], &only_protocol(libc::IPPROTO_TCP)),
        equals(&[libc::SOCK_DGRAM], &only_protocol(libc::IPPROTO_UDP)),
        refuse(libc::EPROTONOSUPPORT),
    ]
    .concat();

    [
        load_arg(0),
        equals(&[libc::AF_INET, libc::AF_INET6], &internet),
        equals(&[libc::AF_UNIX], &allow),
        refuse(libc::EAFNOSUPPORT),
    ]
    .concat()
}

fn send_rules(flags_index: usize) -> Code {
    [
        load_arg(flags_index),
        has_bit(libc::MSG_FASTOPEN, &refuse(libc::EOPNOTSUPP)),
        ret(libc::SECCOMP_RET_ALLOW),
    ]
    .concat()
}

fn setsockopt_rules() -> Code {
    let tcp = [
        load_arg(2),
        equals(&[libc::TCP_ULP], &refuse(libc::ENOPROTOOPT)),
    ]
    .concat();

    [
        load_arg(1),
        equals(&[libc::IPPROTO_TCP], &tcp),
        ret(libc::SECCOMP_RET_ALLOW),
    ]
    .concat()
}

fn filter() -> Code {
    let kill = ret(libc::SECCOMP_RET_KILL_PROCESS);
    let io_uring = [
        libc::SYS_io_uring_setup,
        libc::SYS_io_uring_enter,
        libc::SYS_io_uring_register,
    ];
    let x86_64 = [
        load(mem::offset_of!(seccomp_data, nr)),
        has_bit(X32_SYSCALL_BIT, &kill),
        equals(&io_uring, &refuse(libc::ENOSYS)),
        equals(&[libc::SYS_socket], &socket_rules()),
        equals(&[libc::SYS_sendto, libc::SYS_sendmmsg], &send_rules(3)),
        equals(&[libc::SYS_sendmsg], &send_rules(2)),
        equals(&[libc::SYS_setsockopt], &setsockopt_rules()),
        ret(libc::SECCOMP_RET_ALLOW),
    ]
    .concat();

    [
        load(mem::offset_of!(seccomp_data, arch)),
        equals(&[AUDIT_ARCH_X86_64], &x86_64),
        kill,
    ]
    .concat()
}

/// Installs the filter for this thread and what it executes. Needs no-new-privileges.
pub fn install() -> io::Result<()> {
    let mut filter = filter();
    let program = sock_fprog {
        len: filter.len() as u16,
        filter: filter.as_mut_ptr(),
    };

    // SAFETY: `program` points at `filter`, which holds `len` instructions and outlives the call;
    // the kernel only reads both.
    let result = unsafe {
        libc::syscall(
            libc::SYS_seccomp,
            libc::SECCOMP_SET_MODE_FILTER,
            0,
            &raw const program,
        )
    };

    if result != 0 {
        return Err(io::Error::last_os_error());
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use std::arch::asm;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
    use std::os::unix::net::UnixStream;
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::process::Command;
    use std::{ptr, thread};

    use super::*;

    const INET: i64 = libc::AF_INET as i64;
    const INET6: i64 = libc::AF_INET6 as i64;
    const STREAM: i64 = libc::SOCK_STREAM as i64;
    const DGRAM: i64 = libc::SOCK_DGRAM as i64;
    const SEQPACKET: i64 = libc::SOCK_SEQPACKET as i64;
    const FLAGS: i64 = (libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK) as i64;
    const HIGH: i64 = 1 << 32;

    /// Runs `calls` in a thread of its own, which alone gets the filter.
    fn filtered<T: Send>(calls: impl FnOnce() -> T + Send) -> T {
        let confined = || {
            // SAFETY: this option takes plain numbers.
            let result = unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) };

            assert_eq!(result, 0);
            install().unwrap();

            calls()
        };

        thread::scope(|scope| scope.spawn(confined).join().unwrap())
    }

    /// The error number of the call that just returned `result`, 0 for success.
    fn errno(result: i64) -> c_int {
        if result >= 0 {
            return 0;
        }

        io::Error::last_os_error().raw_os_error().unwrap()
    }

    fn socket(family: i64, kind: i64, protocol: i64) -> Result<OwnedFd, c_int> {
        // SAFETY: `socket` takes plain numbers.
        let fd = unsafe { libc::syscall(libc::SYS_socket, family, kind, protocol) };

        if fd < 0 {
            return Err(errno(fd));
        }

        // SAFETY: the call just returned this descriptor, and nothing else owns it.
        Ok(unsafe { OwnedFd::from_raw_fd(fd as RawFd) })
    }

    #[test]
    fn allows_tcp_udp_and_unix_sockets() {
        let unix = i64::from(libc::AF_UNIX);
        let allowed = [
            (INET, STREAM, 0),
            (INET, STREAM, 6),
            (INET, DGRAM, 0),
            (INET, DGRAM, 17),
            (INET6, STREAM, 0),
            (INET6, STREAM, 6),
            (INET6, DGRAM, 0),
            (INET6, DGRAM, 17),
            (INET | HIGH, STREAM | HIGH, 6 | HIGH),
            (unix, STREAM, 0),
            (unix, DGRAM, 0),
            (unix, SEQPACKET, 0),
        ];

        filtered(|| {
            for (family, kind, protocol) in allowed {
                for kind in [kind, kind | FLAGS] {
                    let result = socket(family, kind, protocol);

                    assert!(result.is_ok(), "{family} {kind} {protocol}: {result:?}");
                }
            }
        });
    }

    #[test]
    fn refuses_other_protocols() {
        let mptcp: i64 = libc::IPPROTO_MPTCP.into();
        let refused = [
            (STREAM, mptcp),
            (STREAM | FLAGS, mptcp),
            (STREAM | HIGH, mptcp | HIGH),
            (STREAM, 256),
            (STREAM, libc::IPPROTO_SCTP.into()),
            (STREAM, 17),
            (DGRAM, 6),
            (STREAM | 0x10, 0),
            (SEQPACKET, 0),
            (libc::SOCK_RAW.into(), libc::IPPROTO_ICMP.into()),
        ];

        filtered(|| {
            for family in [INET, INET6] {
                for (kind, protocol) in refused {
                    let error = socket(family, kind, protocol).err();

                    assert_eq!(
                        error,
                        Some(libc::EPROTONOSUPPORT),
                        "{family} {kind} {protocol}"
                    );
                }
            }
        });
    }

    #[test]
    fn refuses_other_families() {
        filtered(|| {
            let smc = 43;

            for family in [libc::AF_NETLINK, libc::AF_VSOCK, smc] {
                let error = socket(family.into(), STREAM, 0).err();

                assert_eq!(error, Some(libc::EAFNOSUPPORT), "{family}");
            }
        });
    }

    #[test]
    fn hides_io_uring() {
        filtered(|| {
            for number in [
                libc::SYS_io_uring_setup,
                libc::SYS_io_uring_enter,
                libc::SYS_io_uring_register,
            ] {
                // SAFETY: with null pointers and an invalid descriptor no memory is accessed.
                let result = unsafe { libc::syscall(number, -1_i64, 0_i64, 0_i64, 0_i64, 0_i64) };

                assert_eq!(errno(result), libc::ENOSYS, "{number}");
            }
        });
    }

    /// The error numbers of `sendto`, `sendmsg` and `sendmmsg` with `flags`. A unix socket
    /// ignores `MSG_FASTOPEN`, so only the filter can refuse it.
    fn send(flags: i64) -> [c_int; 3] {
        let (socket, _peer) = UnixStream::pair().unwrap();
        let fd = socket.as_raw_fd();
        let mut byte = 0_u8;
        let mut part = libc::iovec {
            iov_base: (&raw mut byte).cast(),
            iov_len: 1,
        };
        // SAFETY: an all-zero mmsghdr is a valid empty one.
        let mut message: libc::mmsghdr = unsafe { mem::zeroed() };

        message.msg_hdr.msg_iov = &raw mut part;
        message.msg_hdr.msg_iovlen = 1;

        let part = &raw const part;
        let message = &raw mut message;
        let address = ptr::null::<libc::sockaddr>();

        // SAFETY: `message` and what it points at are live and of the lengths stated.
        unsafe {
            let data = (*part).iov_base;

            [
                errno(libc::syscall(
                    libc::SYS_sendto,
                    fd,
                    data,
                    1_usize,
                    flags,
                    address,
                    0,
                )),
                errno(libc::syscall(libc::SYS_sendmsg, fd, message, flags)),
                errno(libc::syscall(libc::SYS_sendmmsg, fd, message, 1, flags)),
            ]
        }
    }

    #[test]
    fn refuses_fast_open_in_every_send_call() {
        let fast_open = i64::from(libc::MSG_FASTOPEN);
        let no_signal = i64::from(libc::MSG_NOSIGNAL);

        filtered(|| {
            assert_eq!(send(no_signal), [0; 3]);

            for flags in [fast_open, fast_open | no_signal, fast_open | HIGH] {
                assert_eq!(send(flags), [libc::EOPNOTSUPP; 3], "{flags:#x}");
            }
        });
    }

    #[test]
    fn refuses_only_upper_layer_protocols_as_tcp_option() {
        let tcp = i64::from(libc::IPPROTO_TCP);
        let ulp = i64::from(libc::TCP_ULP);

        filtered(|| {
            let socket = socket(INET, STREAM, 0).unwrap();

            for (level, option, expected) in [
                (tcp, libc::TCP_NODELAY.into(), 0),
                (libc::SOL_SOCKET.into(), libc::SO_KEEPALIVE.into(), 0),
                (tcp, ulp, libc::ENOPROTOOPT),
                (tcp | HIGH, ulp | HIGH, libc::ENOPROTOOPT),
            ] {
                let on: c_int = 1;
                // SAFETY: `on` is live and of the length stated.
                let result = unsafe {
                    libc::syscall(
                        libc::SYS_setsockopt,
                        socket.as_raw_fd(),
                        level,
                        option,
                        &raw const on,
                        mem::size_of_val(&on),
                    )
                };

                assert_eq!(errno(result), expected, "{level} {option}");
            }
        });
    }

    /// The signal that ends a filtered child which makes `call` before its exec.
    fn killed_by(call: fn()) -> Option<c_int> {
        filtered(|| {
            let mut child = Command::new("true");

            // SAFETY: the closure runs between fork and exec and only makes system calls.
            unsafe {
                child.pre_exec(move || {
                    // Without this the expected death leaves a core dump.
                    libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0);
                    call();

                    Ok(())
                });
            }

            child.status().unwrap().signal()
        })
    }

    #[test]
    fn kills_callers_of_the_other_system_call_tables() {
        let x32 = || {
            // SAFETY: getpid takes no arguments.
            unsafe { libc::syscall(i64::from(X32_SYSCALL_BIT) | libc::SYS_getpid) };
        };
        let i386 = || {
            // SAFETY: 20 is getpid in the 32-bit table; the kernel may clear r8 to r11.
            unsafe {
                asm!(
                    "int 0x80",
                    inout("eax") 20 => _,
                    out("r8") _,
                    out("r9") _,
                    out("r10") _,
                    out("r11") _,
                );
            }
        };

        assert_eq!(killed_by(|| ()), None);
        assert_eq!(killed_by(x32), Some(libc::SIGSYS));
        assert_eq!(killed_by(i386), Some(libc::SIGSYS));
    }
}
