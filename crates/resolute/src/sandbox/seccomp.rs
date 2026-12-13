use std::io;

use super::policy;

#[repr(C)]
#[derive(Clone, Copy)]
struct SockFilter {
    code: u16,
    jt: u8,
    jf: u8,
    k: u32,
}

#[repr(C)]
struct SockFprog {
    len: u16,
    filter: *const SockFilter,
}

const BPF_LD_W_ABS: u16 = 0x20;
const BPF_JMP_JEQ_K: u16 = 0x15;
const BPF_JMP_JSET_K: u16 = 0x45;

const BPF_RET_K: u16 = 0x06;
const BPF_ALU_AND_K: u16 = 0x54;

const OFFSET_NR: u32 = 0;
const OFFSET_ARCH: u32 = 4;

const SECCOMP_RET_KILL_PROCESS: u32 = 0x8000_0000;
const SECCOMP_RET_ERRNO: u32 = 0x0005_0000;
const SECCOMP_RET_ALLOW: u32 = 0x7fff_0000;

#[cfg(target_arch = "x86_64")]
const EXPECTED_ARCH: u32 = 0xc000_003e;
#[cfg(target_arch = "aarch64")]
const EXPECTED_ARCH: u32 = 0xc000_00b7;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Options {
    pub deny_network: bool,
    pub deny_subprocess: bool,
    pub deny_host_ipc: bool,
}

impl Options {
    pub fn standard() -> Options {
        Options::default()
    }

    pub fn without_network(self) -> Options {
        Options { deny_network: true, ..self }
    }
}

fn host_ipc_numbers() -> Vec<Blocked> {
    vec![
        ("shmget", libc::SYS_shmget, policy::OnViolation::SoftError),
        ("shmat", libc::SYS_shmat, policy::OnViolation::SoftError),
        ("shmctl", libc::SYS_shmctl, policy::OnViolation::SoftError),
        ("shmdt", libc::SYS_shmdt, policy::OnViolation::SoftError),
        ("msgget", libc::SYS_msgget, policy::OnViolation::SoftError),
        ("msgsnd", libc::SYS_msgsnd, policy::OnViolation::SoftError),
        ("msgrcv", libc::SYS_msgrcv, policy::OnViolation::SoftError),
        ("msgctl", libc::SYS_msgctl, policy::OnViolation::SoftError),
        ("semget", libc::SYS_semget, policy::OnViolation::SoftError),
        ("semop", libc::SYS_semop, policy::OnViolation::SoftError),
        ("semtimedop", libc::SYS_semtimedop, policy::OnViolation::SoftError),
        ("semctl", libc::SYS_semctl, policy::OnViolation::SoftError),
    ]
}

fn network_numbers() -> Vec<Blocked> {
    let mut out: Vec<Blocked> = Vec::new();
    let mut add =
        |name: &'static str, nr: libc::c_long| out.push((name, nr, policy::OnViolation::SoftError));
    add("socket", libc::SYS_socket);
    add("socketpair", libc::SYS_socketpair);
    add("connect", libc::SYS_connect);
    add("sendto", libc::SYS_sendto);
    add("sendmsg", libc::SYS_sendmsg);
    add("sendmmsg", libc::SYS_sendmmsg);
    add("bind", libc::SYS_bind);
    add("listen", libc::SYS_listen);
    add("io_uring_setup", libc::SYS_io_uring_setup);
    add("io_uring_enter", libc::SYS_io_uring_enter);
    add("io_uring_register", libc::SYS_io_uring_register);
    out
}

type Blocked = (&'static str, libc::c_long, policy::OnViolation);

fn blocked_numbers() -> Vec<Blocked> {
    let mut out: Vec<Blocked> = policy::BLOCKED_SYSCALLS
        .iter()
        .filter_map(|(name, _)| number_of(name).map(|nr| (*name, nr, policy::on_violation(name))))
        .collect();
    dedup_by_number(&mut out);
    out
}

fn dedup_by_number(out: &mut Vec<Blocked>) {
    out.sort_by_key(|(_, nr, action)| {
        (
            *nr,
            match action {
                policy::OnViolation::Kill => 0,
                policy::OnViolation::SoftError => 1,
            },
        )
    });
    out.dedup_by_key(|(_, nr, _)| *nr);
}

pub fn covered() -> Vec<&'static str> {
    let numbers: Vec<libc::c_long> = blocked_numbers().into_iter().map(|(_, nr, _)| nr).collect();
    let mut names: Vec<&'static str> = policy::BLOCKED_SYSCALLS
        .iter()
        .map(|(name, _)| *name)
        .filter(|name| number_of(name).is_some_and(|nr| numbers.contains(&nr)))
        .collect();
    names.sort_unstable();
    names
}

fn number_of(name: &str) -> Option<libc::c_long> {
    Some(match name {
        "ptrace" => libc::SYS_ptrace,
        "mount" => libc::SYS_mount,
        "umount" | "umount2" => libc::SYS_umount2,
        "reboot" => libc::SYS_reboot,
        "kexec_load" => libc::SYS_kexec_load,
        "kexec_file_load" => libc::SYS_kexec_file_load,
        "init_module" => libc::SYS_init_module,
        "finit_module" => libc::SYS_finit_module,
        "delete_module" => libc::SYS_delete_module,
        "setns" => libc::SYS_setns,
        "unshare" => libc::SYS_unshare,
        "keyctl" => libc::SYS_keyctl,
        "add_key" => libc::SYS_add_key,
        "request_key" => libc::SYS_request_key,
        "bpf" => libc::SYS_bpf,
        "perf_event_open" => libc::SYS_perf_event_open,
        "lookup_dcookie" => libc::SYS_lookup_dcookie,
        "kcmp" => libc::SYS_kcmp,
        "move_mount" => libc::SYS_move_mount,
        "open_tree" => libc::SYS_open_tree,
        "fsopen" => libc::SYS_fsopen,
        "fsconfig" => libc::SYS_fsconfig,
        "fsmount" => libc::SYS_fsmount,
        "fspick" => libc::SYS_fspick,
        "mount_setattr" => libc::SYS_mount_setattr,
        "pivot_root" => libc::SYS_pivot_root,
        "chroot" => libc::SYS_chroot,
        "userfaultfd" => libc::SYS_userfaultfd,
        "process_vm_readv" => libc::SYS_process_vm_readv,
        "process_vm_writev" => libc::SYS_process_vm_writev,
        "pidfd_getfd" => libc::SYS_pidfd_getfd,
        "open_by_handle_at" => libc::SYS_open_by_handle_at,
        "io_uring_setup" => libc::SYS_io_uring_setup,
        "io_uring_enter" => libc::SYS_io_uring_enter,
        "io_uring_register" => libc::SYS_io_uring_register,
        _ => return None,
    })
}

fn program(options: Options) -> Vec<SockFilter> {
    let mut blocked = blocked_numbers();
    if options.deny_host_ipc {
        blocked.extend(host_ipc_numbers());
        dedup_by_number(&mut blocked);
    }
    if options.deny_network {
        blocked.extend(network_numbers_a_local_pair_survives());
        dedup_by_number(&mut blocked);
    }
    if options.deny_subprocess {
        #[cfg(target_arch = "x86_64")]
        blocked.extend([
            ("fork", libc::SYS_fork, policy::OnViolation::SoftError),
            ("vfork", libc::SYS_vfork, policy::OnViolation::SoftError),
        ]);
        dedup_by_number(&mut blocked);
    }
    assemble(options, &blocked, options.deny_network, options.deny_network, true)
}

fn assemble_policy_program(options: Options, blocked: &[Blocked]) -> Vec<SockFilter> {
    assemble_with_local_services(options, blocked, false, true)
}

fn network_numbers_a_local_pair_survives() -> Vec<Blocked> {
    network_numbers().into_iter().filter(|(name, _, _)| !matches!(*name, "socketpair" | "sendto")).collect()
}

fn assemble_with_local_services(options: Options, blocked: &[Blocked], deny_unix: bool, guard_modes: bool) -> Vec<SockFilter> {
    assemble(options, blocked, deny_unix, false, guard_modes)
}

fn assemble(options: Options, blocked: &[Blocked], deny_unix: bool, send_only_where_connected: bool, guard_modes: bool) -> Vec<SockFilter> {
    let mut modes = Vec::new();
    if guard_modes {
        modes.extend([(libc::SYS_fchmod, 24, None), (libc::SYS_fchmodat, 32, None), (libc::SYS_fchmodat2, 32, None), (libc::SYS_openat, 40, Some(32)), (libc::SYS_mknodat, 32, None)]);
        #[cfg(target_arch = "x86_64")]
        modes.extend([(libc::SYS_chmod, 24, None), (libc::SYS_creat, 24, None), (libc::SYS_open, 32, Some(24)), (libc::SYS_mknod, 24, None)]);
    }
    let n = blocked.len() as u8;
    let compatibility = u8::from(cfg!(target_arch = "x86_64"));
    let mode_instructions: u8 = modes.iter().map(|(_, _, flags)| if flags.is_some() { 7 } else { 5 }).sum();
    let extra = mode_instructions + if guard_modes { 2 } else { 0 } + compatibility + 7 + if deny_unix { 13 } else { 0 } + if send_only_where_connected { 7 } else { 0 } + if options.deny_subprocess { 5 } else { 0 };

    let stmt = |code: u16, k: u32| SockFilter {
        code,
        jt: 0,
        jf: 0,
        k,
    };
    let jump = |code: u16, k: u32, jt: u8, jf: u8| SockFilter { code, jt, jf, k };

    let allow_at = 3 + extra + n;
    let deny_at = allow_at + 1;
    let kill_at = deny_at + 1;

    let mut filter = Vec::with_capacity(kill_at as usize + 1);
    filter.push(stmt(BPF_LD_W_ABS, OFFSET_ARCH));
    filter.push(jump(BPF_JMP_JEQ_K, EXPECTED_ARCH, 0, kill_at - 2));
    filter.push(stmt(BPF_LD_W_ABS, OFFSET_NR));
    #[cfg(target_arch = "x86_64")]
    filter.push(jump(BPF_JMP_JSET_K, 0x4000_0000, kill_at - 4, 0));

    filter.push(jump(BPF_JMP_JEQ_K, libc::SYS_clone3 as u32, 0, 1));
    filter.push(stmt(BPF_RET_K, SECCOMP_RET_ERRNO | libc::ENOSYS as u32));
    filter.push(jump(BPF_JMP_JEQ_K, libc::SYS_clone as u32, 0, 3));
    filter.push(stmt(BPF_LD_W_ABS, 16));
    let namespace_flags = libc::CLONE_NEWUSER | libc::CLONE_NEWNS | libc::CLONE_NEWPID | libc::CLONE_NEWIPC | libc::CLONE_NEWNET | libc::CLONE_NEWUTS | libc::CLONE_NEWCGROUP | 0x80;
    filter.push(jump(BPF_JMP_JSET_K, namespace_flags as u32, 0, 1));
    filter.push(stmt(BPF_RET_K, SECCOMP_RET_ERRNO | libc::EPERM as u32));
    filter.push(stmt(BPF_LD_W_ABS, OFFSET_NR));

    if deny_unix {
        filter.push(jump(BPF_JMP_JEQ_K, libc::SYS_socket as u32, 0, 4));
        filter.push(stmt(BPF_LD_W_ABS, 16));
        filter.push(jump(BPF_JMP_JEQ_K, libc::AF_UNIX as u32, 0, 1));
        filter.push(stmt(BPF_RET_K, SECCOMP_RET_ERRNO | libc::EPERM as u32));
        filter.push(stmt(BPF_LD_W_ABS, OFFSET_NR));
        filter.push(jump(BPF_JMP_JEQ_K, libc::SYS_socketpair as u32, 0, 7));
        filter.push(stmt(BPF_LD_W_ABS, 16));
        filter.push(jump(BPF_JMP_JEQ_K, libc::AF_UNIX as u32, 0, 3));
        filter.push(stmt(BPF_LD_W_ABS, 24));
        filter.push(stmt(BPF_ALU_AND_K, 0xf));
        filter.push(jump(BPF_JMP_JEQ_K, libc::SOCK_STREAM as u32, 1, 0));
        filter.push(stmt(BPF_RET_K, SECCOMP_RET_ERRNO | libc::EPERM as u32));
        filter.push(stmt(BPF_LD_W_ABS, OFFSET_NR));
    }

    if send_only_where_connected {
        filter.push(jump(BPF_JMP_JEQ_K, libc::SYS_sendto as u32, 0, 5));
        filter.push(stmt(BPF_LD_W_ABS, 48));
        filter.push(jump(BPF_JMP_JEQ_K, 0, 0, 2));
        filter.push(stmt(BPF_LD_W_ABS, 52));
        filter.push(jump(BPF_JMP_JEQ_K, 0, 1, 0));
        filter.push(stmt(BPF_RET_K, SECCOMP_RET_ERRNO | libc::EPERM as u32));
        filter.push(stmt(BPF_LD_W_ABS, OFFSET_NR));
    }

    if options.deny_subprocess {
        filter.push(jump(BPF_JMP_JEQ_K, libc::SYS_clone as u32, 0, 3));
        filter.push(stmt(BPF_LD_W_ABS, 16));
        filter.push(jump(BPF_JMP_JSET_K, libc::CLONE_THREAD as u32, 1, 0));
        filter.push(stmt(BPF_RET_K, SECCOMP_RET_ERRNO | libc::EPERM as u32));
        filter.push(stmt(BPF_LD_W_ABS, OFFSET_NR));
    }

    if guard_modes {
        filter.push(jump(BPF_JMP_JEQ_K, libc::SYS_openat2 as u32, 0, 1));
        filter.push(stmt(BPF_RET_K, SECCOMP_RET_ERRNO | libc::ENOSYS as u32));
    }
    for (nr, offset, flags) in modes {
        filter.push(jump(BPF_JMP_JEQ_K, nr as u32, 0, if flags.is_some() { 6 } else { 4 }));
        if let Some(flags) = flags {
            filter.push(stmt(BPF_LD_W_ABS, flags));
            filter.push(jump(BPF_JMP_JSET_K, (libc::O_CREAT | (libc::O_TMPFILE & !libc::O_DIRECTORY)) as u32, 0, 3));
        }
        filter.push(stmt(BPF_LD_W_ABS, offset));
        filter.push(jump(BPF_JMP_JSET_K, libc::S_ISUID | libc::S_ISGID, 0, 1));
        filter.push(stmt(BPF_RET_K, SECCOMP_RET_ERRNO | libc::EPERM as u32));
        filter.push(stmt(BPF_LD_W_ABS, OFFSET_NR));
    }

    for (index, (_, nr, action)) in blocked.iter().enumerate() {
        let here = 3 + extra + index as u8;
        let target = match action {
            policy::OnViolation::SoftError => deny_at,
            policy::OnViolation::Kill => kill_at,
        };
        filter.push(jump(BPF_JMP_JEQ_K, *nr as u32, target - here - 1, 0));
    }

    filter.push(stmt(BPF_RET_K, SECCOMP_RET_ALLOW));
    filter.push(stmt(
        BPF_RET_K,
        SECCOMP_RET_ERRNO | (libc::EPERM as u32 & 0x0000_ffff),
    ));
    filter.push(stmt(BPF_RET_K, SECCOMP_RET_KILL_PROCESS));
    filter
}

pub struct Prepared {
    filter: Vec<SockFilter>,
}

pub fn filter_for(options: Options) -> Prepared {
    Prepared {
        filter: program(options),
    }
}

pub fn local_services_confinement_filter() -> Prepared {
    let blocked: Vec<_> = network_numbers().into_iter().filter(|(name, _, _)| name.starts_with("io_uring_")).collect();
    Prepared { filter: assemble_with_local_services(Options::standard(), &blocked, true, true) }
}

pub fn host_ipc_confinement_filter() -> Prepared {
    Prepared { filter: assemble_policy_program(Options::standard(), &host_ipc_numbers()) }
}

pub fn network_confinement_filter() -> Prepared {
    Prepared { filter: assemble(Options::standard(), &network_numbers_a_local_pair_survives(), true, true, true) }
}

impl Prepared {
    pub fn install_here(&self) -> io::Result<()> {
        super::set_no_new_privs()?;
        install_program(&self.filter)
    }
}

fn install_program(filter: &[SockFilter]) -> io::Result<()> {
    let prog = SockFprog {
        len: filter.len() as u16,
        filter: filter.as_ptr(),
    };
    // SAFETY: `prog` points at `filter`, which outlives this call, and the
    // lengths agree by construction. PR_SET_SECCOMP with SECCOMP_MODE_FILTER is
    // the documented interface and takes exactly this shape.
    let rc = unsafe {
        libc::prctl(
            libc::PR_SET_SECCOMP,
            libc::SECCOMP_MODE_FILTER,
            &prog as *const SockFprog,
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub fn declared_blocked_syscalls() -> Vec<(&'static str, Option<libc::c_long>)> {
    policy::BLOCKED_SYSCALLS
        .iter()
        .map(|(name, _)| (*name, number_of(name)))
        .collect()
}

impl Prepared {
    pub fn refuses_syscall(&self, nr: libc::c_long) -> bool {
        run_the_program(&self.filter, EXPECTED_ARCH, nr as u32) != SECCOMP_RET_ALLOW
    }
}

fn run_the_program(filter: &[SockFilter], arch: u32, nr: u32) -> u32 {
    run_with_argument(filter, arch, nr, 0)
}

fn run_with_argument(filter: &[SockFilter], arch: u32, nr: u32, argument: u32) -> u32 {
    run_with_arguments(filter, arch, nr, [argument, 0, 0, 0, 0, 0])
}

fn run_with_arguments(filter: &[SockFilter], arch: u32, nr: u32, arguments: [u32; 6]) -> u32 {
    run_with_full_arguments(filter, arch, nr, arguments.map(u64::from))
}

fn run_with_full_arguments(filter: &[SockFilter], arch: u32, nr: u32, arguments: [u64; 6]) -> u32 {
    let mut accumulator = 0u32;
    let mut at = 0usize;
    while let Some(instruction) = filter.get(at) {
        match instruction.code {
            BPF_LD_W_ABS => {
                accumulator = match instruction.k {
                    OFFSET_NR => nr,
                    OFFSET_ARCH => arch,
                    offset if (16..64).contains(&offset) && (offset - 16) % 8 == 0 => arguments[((offset - 16) / 8) as usize] as u32,
                    offset if (16..64).contains(&offset) && (offset - 16) % 8 == 4 => (arguments[((offset - 16) / 8) as usize] >> 32) as u32,
                    _ => return SECCOMP_RET_KILL_PROCESS,
                };
                at += 1;
            }
            BPF_JMP_JEQ_K => {
                let skip = match accumulator == instruction.k {
                    true => instruction.jt,
                    false => instruction.jf,
                };
                at += 1 + usize::from(skip);
            }
            BPF_JMP_JSET_K => {
                let skip = if accumulator & instruction.k != 0 { instruction.jt } else { instruction.jf };
                at += 1 + usize::from(skip);
            }
            BPF_ALU_AND_K => { accumulator &= instruction.k; at += 1; }
            BPF_RET_K => return instruction.k,
            _ => return SECCOMP_RET_KILL_PROCESS,
        }
    }
    SECCOMP_RET_KILL_PROCESS
}

pub fn filter_installed() -> bool {
    // SAFETY: the getter form takes no output pointer and returns the mode.
    unsafe { libc::prctl(libc::PR_GET_SECCOMP) == 2 }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_built_program_refuses_what_the_policy_blocks_and_lets_an_ordinary_call_through() {
        let standard = super::filter_for(super::Options::standard());
        for (name, nr) in super::declared_blocked_syscalls() {
            let nr = nr.unwrap_or_else(|| panic!("`{name}` has no number on this architecture"));
            assert!(standard.refuses_syscall(nr), "the filter lets `{name}` through");
        }
        assert!(!standard.refuses_syscall(libc::SYS_read), "the filter refuses an ordinary read");
        assert!(!standard.refuses_syscall(libc::SYS_socket));
        let offline = super::filter_for(super::Options::standard().without_network());
        assert!(offline.refuses_syscall(libc::SYS_socket), "no network, and a socket is let through");
    }

    use super::*;

    #[test]
    fn every_syscall_in_the_declared_table_is_covered_on_this_architecture() {
        let covered = covered();
        let missing: Vec<&str> = policy::BLOCKED_SYSCALLS
            .iter()
            .map(|(name, _)| *name)
            .filter(|name| !covered.contains(name))
            .collect();
        assert!(
            missing.is_empty(),
            "these are blacklisted and the filter cannot block them here: {missing:?}"
        );
    }

    #[test]
    fn the_program_checks_the_architecture_before_it_reads_a_syscall_number() {
        let program = program(Options::standard());
        assert_eq!(program[0].code, BPF_LD_W_ABS);
        assert_eq!(program[0].k, OFFSET_ARCH);
        assert_eq!(program[1].code, BPF_JMP_JEQ_K);
        assert_eq!(program[1].k, EXPECTED_ARCH);
        assert_eq!(program[2].code, BPF_LD_W_ABS);
        assert_eq!(program[2].k, OFFSET_NR);
    }

    #[test]
    fn a_foreign_architecture_is_killed_and_a_blocked_call_gets_eperm() {
        let program = program(Options::standard());
        let kill = program.last().expect("a program");
        assert_eq!(kill.code, BPF_RET_K);
        assert_eq!(kill.k, SECCOMP_RET_KILL_PROCESS);

        let deny = &program[program.len() - 2];
        assert_eq!(deny.k & 0xffff_0000, SECCOMP_RET_ERRNO);
        assert_eq!(deny.k & 0x0000_ffff, libc::EPERM as u32);

        let allow = &program[program.len() - 3];
        assert_eq!(allow.k, SECCOMP_RET_ALLOW);
    }

    #[test]
    fn the_arch_check_jumps_to_the_kill_return() {
        let program = program(Options::standard());
        let jf = program[1].jf as usize;
        assert_eq!(
            2 + jf,
            program.len() - 1,
            "the arch mismatch must reach kill"
        );
    }

    #[test]
    fn every_comparison_lands_on_the_return_its_classification_names() {
        let blocked = blocked_numbers();
        let program = program(Options::standard());
        let deny_index = program.len() - 2;
        let kill_index = program.len() - 1;

        let comparisons: Vec<(usize, &SockFilter)> = program
            .iter()
            .enumerate()
            .skip(3)
            .filter(|(_, i)| i.code == BPF_JMP_JEQ_K && blocked.iter().any(|(_, nr, _)| i.k == *nr as u32))
            .collect();
        assert_eq!(
            comparisons.len(),
            blocked.len(),
            "one comparison per blocked call"
        );

        let mut killed = 0;
        for ((index, instruction), (name, nr, action)) in comparisons.iter().zip(blocked.iter()) {
            assert_eq!(instruction.k, *nr as u32, "{name} is compared out of order");
            let want = match action {
                policy::OnViolation::SoftError => deny_index,
                policy::OnViolation::Kill => {
                    killed += 1;
                    kill_index
                }
            };
            assert_eq!(
                index + 1 + instruction.jt as usize,
                want,
                "{name} lands on the wrong return"
            );
            assert_eq!(instruction.jf, 0, "a miss must fall through");
        }

        assert!(killed > 0, "no syscall routes to the kill return");
    }

    #[test]
    fn the_eleven_escape_class_calls_are_the_ones_that_kill() {
        let killing: Vec<libc::c_long> = blocked_numbers()
            .into_iter()
            .filter(|(_, _, a)| *a == policy::OnViolation::Kill)
            .map(|(_, nr, _)| nr)
            .collect();
        for name in policy::KILLED_SYSCALLS {
            let nr = number_of(name).expect("an escape-class call has a number here");
            assert!(killing.contains(&nr), "{name} does not kill");
        }
        let soft: Vec<&str> = policy::BLOCKED_SYSCALLS
            .iter()
            .map(|(name, _)| *name)
            .filter(|name| !policy::KILLED_SYSCALLS.contains(name))
            .filter(|name| number_of(name).is_some_and(|nr| killing.contains(&nr)))
            .collect();
        assert!(soft.is_empty(), "these must stay a soft error: {soft:?}");
    }

    #[test]
    fn the_network_extension_never_kills() {
        let program = program(Options::standard().without_network());
        let kill_index = program.len() - 1;
        let network: Vec<libc::c_long> =
            network_numbers().into_iter().map(|(_, nr, _)| nr).collect();
        for (index, instruction) in program.iter().enumerate().skip(3) {
            if instruction.code != BPF_JMP_JEQ_K || !network.contains(&(instruction.k as i64)) {
                continue;
            }
            assert_ne!(
                index + 1 + instruction.jt as usize,
                kill_index,
                "a network call at {index} kills the process"
            );
        }
    }

    #[test]
    fn a_number_carried_by_both_classes_keeps_the_kill() {
        let mut pair: Vec<Blocked> = vec![
            ("soft", 42, policy::OnViolation::SoftError),
            ("hard", 42, policy::OnViolation::Kill),
        ];
        dedup_by_number(&mut pair);
        assert_eq!(pair.len(), 1);
        assert_eq!(pair[0].2, policy::OnViolation::Kill);

        let mut reversed: Vec<Blocked> = vec![
            ("hard", 42, policy::OnViolation::Kill),
            ("soft", 42, policy::OnViolation::SoftError),
        ];
        dedup_by_number(&mut reversed);
        assert_eq!(reversed.len(), 1);
        assert_eq!(reversed[0].2, policy::OnViolation::Kill);
    }

    #[test]
    fn the_program_fits_the_kernels_instruction_limit() {
        assert!(
            program(Options::standard()).len() < 4096,
            "{}",
            program(Options::standard()).len()
        );
    }

    #[test]
    fn nothing_is_compared_twice() {
        let numbers: Vec<libc::c_long> =
            blocked_numbers().into_iter().map(|(_, nr, _)| nr).collect();
        let mut sorted = numbers.clone();
        sorted.dedup();
        assert_eq!(sorted.len(), numbers.len(), "a syscall is compared twice");
    }

    fn a_project_beside_the_temporary_folder() -> std::path::PathBuf {
        let project = crate::storage::scratch::root().join(format!("seccomp-project-{}", std::process::id()));
        std::fs::create_dir_all(&project).unwrap();
        project
    }

    fn under(confinement: crate::sandbox::run::Confinement, code: &str) -> (bool, String) {
        let done = crate::sandbox::run::confined(
            "python3",
            &["-c", code],
            &a_project_beside_the_temporary_folder(),
            crate::sandbox::run::Confinement { no_new_privs: false, ..confinement },
            &crate::security::egress::Allowlist::default(),
        )
        .expect("the child ran");
        (
            done.exit_code == Some(0),
            format!(
                "{}{}",
                String::from_utf8_lossy(&done.stdout),
                String::from_utf8_lossy(&done.stderr)
            ),
        )
    }

    const OPEN_A_SOCKET: &str =
        "import socket; socket.socket(socket.AF_INET, socket.SOCK_STREAM); print('opened')";

    #[test]
    fn control_a_socket_opens_when_the_network_is_not_denied() {
        let (ok, out) = under(crate::sandbox::run::Confinement::standard(), OPEN_A_SOCKET);
        assert!(
            ok,
            "the control must succeed or the denial proves nothing: {out}"
        );
        assert!(out.contains("opened"), "{out}");
    }

    #[test]
    fn a_child_denied_the_network_cannot_open_a_socket_at_all() {
        let (ok, out) = under(
            crate::sandbox::run::Confinement::standard().without_network(),
            OPEN_A_SOCKET,
        );
        assert!(!ok, "the socket call must fail: {out}");
        assert!(
            out.contains("PermissionError") || out.contains("Operation not permitted"),
            "expected EPERM from the filter, got: {out}"
        );
    }

    const SOCKETS_UNDER_NO_NETWORK: &str = "import asyncio, socket\n\
        def tried(make):\n\
        \x20   try:\n\
        \x20       make()\n\
        \x20       return 'made'\n\
        \x20   except PermissionError:\n\
        \x20       return 'refused'\n\
        \x20   except OSError as other:\n\
        \x20       return 'failed ' + str(other.errno)\n\
        a, b = socket.socketpair()\n\
        a.sendall(b'x')\n\
        print('pair', b.recv(1) == b'x')\n\
        asyncio.new_event_loop().close()\n\
        print('loop started')\n\
        print('unix socket', tried(lambda: socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)))\n\
        print('datagram pair', tried(lambda: socket.socketpair(socket.AF_UNIX, socket.SOCK_DGRAM)))\n\
        print('seqpacket pair', tried(lambda: socket.socketpair(socket.AF_UNIX, socket.SOCK_SEQPACKET)))\n\
        print('inet pair', tried(lambda: socket.socketpair(socket.AF_INET, socket.SOCK_STREAM)))\n\
        print('inet socket', tried(lambda: socket.socket(socket.AF_INET, socket.SOCK_STREAM)))\n\
        print('addressed send', tried(lambda: a.sendto(b'x', '/nowhere')))\n";

    fn sockets_under(confinement: crate::sandbox::run::Confinement) -> String {
        let done = crate::sandbox::run::confined(
            "python3",
            &["-c", SOCKETS_UNDER_NO_NETWORK],
            &a_project_beside_the_temporary_folder(),
            confinement,
            &crate::security::egress::Allowlist::default(),
        )
        .expect("the child ran");
        format!("{}{}", String::from_utf8_lossy(&done.stdout), String::from_utf8_lossy(&done.stderr))
    }

    #[test]
    fn under_no_network_only_an_anonymous_local_stream_pair_is_made() {
        let no_network = crate::sandbox::run::Confinement::standard().without_network();
        let roads = [
            ("the full filter", crate::sandbox::run::Confinement { no_new_privs: false, ..no_network }),
            ("the network filter alone", crate::sandbox::run::Confinement { seccomp: false, ..no_network }),
        ];
        for (road, confinement) in roads {
            let said = sockets_under(confinement);
            assert!(said.contains("pair True") && said.contains("loop started"), "{road}: an anonymous AF_UNIX stream pair, which every asyncio event loop makes at start, was refused under network none: {said}");
            for refused in ["unix socket refused", "datagram pair refused", "seqpacket pair refused", "inet pair refused", "inet socket refused", "addressed send refused"] {
                assert!(said.contains(refused), "{road}: `{refused}` expected under network none: {said}");
            }
        }
        let open = sockets_under(crate::sandbox::run::Confinement { no_new_privs: false, ..crate::sandbox::run::Confinement::standard() });
        assert!(open.contains("unix socket made") && open.contains("datagram pair made") && !open.contains("addressed send refused"), "the control failed: with the network allowed these were refused too, so the refusals above prove nothing: {open}");
    }

    #[test]
    fn the_filter_emulator_reads_both_halves_of_every_argument() {
        for slot in 0..6 {
            let mut arguments = [0u64; 6];
            arguments[slot] = (1u64 << 32) | 3;
            for (half, expected) in [(0u32, 3u32), (4, 1)] {
                let offset = 16 + slot as u32 * 8 + half;
                let probe = [SockFilter { code: BPF_LD_W_ABS, jt: 0, jf: 0, k: offset }, SockFilter { code: BPF_JMP_JEQ_K, jt: 0, jf: 1, k: expected }, SockFilter { code: BPF_RET_K, jt: 0, jf: 0, k: SECCOMP_RET_ALLOW }, SockFilter { code: BPF_RET_K, jt: 0, jf: 0, k: SECCOMP_RET_ERRNO }];
                assert_eq!(run_with_full_arguments(&probe, EXPECTED_ARCH, libc::SYS_sendto as u32, arguments), SECCOMP_RET_ALLOW, "slot {slot} half {half}");
                assert_eq!(run_with_full_arguments(&probe, EXPECTED_ARCH, libc::SYS_sendto as u32, [0; 6]), SECCOMP_RET_ERRNO, "slot {slot} half {half} control");
            }
        }
    }

    #[test]
    fn an_address_with_only_its_high_half_set_is_not_null() {
        let refused = SECCOMP_RET_ERRNO | libc::EPERM as u32;
        for prepared in [filter_for(Options::standard().without_network()), network_confinement_filter()] {
            for address in [1, 1u64 << 32, u64::MAX] {
                assert_eq!(run_with_full_arguments(&prepared.filter, EXPECTED_ARCH, libc::SYS_sendto as u32, [3, 0, 1, 0, address, 16]), refused);
            }
            assert_eq!(run_with_full_arguments(&prepared.filter, EXPECTED_ARCH, libc::SYS_sendto as u32, [3, 0, 1, 0, 0, 0]), SECCOMP_RET_ALLOW);
        }
    }

    #[test]
    fn connect_is_denied_and_not_only_socket_creation() {
        assert!(
            covered_with_network().contains(&"connect"),
            "blocking socket() alone leaves an inherited descriptor usable"
        );
        for call in ["socket", "connect", "sendmsg", "sendmmsg"] {
            assert!(
                covered_with_network().contains(&call),
                "{call} is not blocked"
            );
        }
        let refused = SECCOMP_RET_ERRNO | libc::EPERM as u32;
        for (name, prepared) in [("the full filter", filter_for(Options::standard().without_network())), ("the network filter", network_confinement_filter())] {
            let answer = |nr: libc::c_long, arguments: [u32; 6]| run_with_arguments(&prepared.filter, EXPECTED_ARCH, nr as u32, arguments);
            for nr in [libc::SYS_socket, libc::SYS_connect, libc::SYS_sendmsg, libc::SYS_sendmmsg, libc::SYS_bind, libc::SYS_listen] {
                assert_eq!(answer(nr, [libc::AF_INET as u32, libc::SOCK_STREAM as u32, 0, 0, 0, 0]), refused, "{name} lets network syscall {nr} through");
            }
            assert_eq!(answer(libc::SYS_sendto, [3, 0, 1, 0, 0x7000, 16]), refused, "{name} lets a send to an address through, the one egress an inherited unconnected socket has");
            assert_eq!(answer(libc::SYS_sendto, [3, 0, 1, 0, 0, 0]), SECCOMP_RET_ALLOW, "{name} refuses a send on a connected socket, which is what send() is on this machine");
        }
    }

    #[test]
    fn only_an_anonymous_local_stream_pair_is_made_by_the_built_filters() {
        let refused = SECCOMP_RET_ERRNO | libc::EPERM as u32;
        let stream_closed_on_exec = (libc::SOCK_STREAM | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK) as u32;
        for (name, prepared) in [
            ("the full filter without network", filter_for(Options::standard().without_network())),
            ("the network filter", network_confinement_filter()),
            ("the local services filter", local_services_confinement_filter()),
        ] {
            let pair = |family: libc::c_int, kind: u32| run_with_arguments(&prepared.filter, EXPECTED_ARCH, libc::SYS_socketpair as u32, [family as u32, kind, 0, 0, 0, 0]);
            assert_eq!(pair(libc::AF_UNIX, stream_closed_on_exec), SECCOMP_RET_ALLOW, "{name} refuses the anonymous stream pair an event loop needs");
            for (family, kind) in [(libc::AF_INET, libc::SOCK_STREAM as u32), (libc::AF_TIPC, libc::SOCK_STREAM as u32), (libc::AF_NETLINK, libc::SOCK_DGRAM as u32), (libc::AF_INET6, stream_closed_on_exec), (libc::AF_UNIX, libc::SOCK_DGRAM as u32), (libc::AF_UNIX, libc::SOCK_SEQPACKET as u32)] {
                assert_eq!(pair(family, kind), refused, "{name} lets socketpair({family}, {kind:#x}) through, and a family that is not loaded is loaded for it");
            }
            assert_eq!(run_with_arguments(&prepared.filter, EXPECTED_ARCH, libc::SYS_socket as u32, [libc::AF_UNIX as u32, libc::SOCK_STREAM as u32, 0, 0, 0, 0]), refused, "{name} lets a named local socket be made");
        }
    }

    #[test]
    fn the_blocklist_is_unchanged_by_the_network_option() {
        let standard: Vec<libc::c_long> = program(Options::standard())
            .iter()
            .map(|f| f.k as libc::c_long)
            .collect();
        for (name, nr, _) in blocked_numbers() {
            assert!(standard.contains(&nr), "{name} left the filter");
        }
        let extended: Vec<libc::c_long> = program(Options::standard().without_network())
            .iter()
            .map(|f| f.k as libc::c_long)
            .collect();
        for (name, nr, _) in blocked_numbers() {
            assert!(extended.contains(&nr), "{name} left the extended filter");
        }
    }

    fn call_libc(
        confinement: crate::sandbox::run::Confinement,
        name: &str,
        args: &str,
    ) -> crate::sandbox::run::Completed {
        let code = format!(
            "import ctypes; libc = ctypes.CDLL(None, use_errno=True); \
             libc.{name}({args}); print('survived')"
        );
        crate::sandbox::run::confined(
            "python3",
            &["-c", &code],
            &a_project_beside_the_temporary_folder(),
            crate::sandbox::run::Confinement { no_new_privs: false, ..confinement },
            &crate::security::egress::Allowlist::default(),
        )
        .expect("the child ran")
    }

    const CLONE_NEWNS: &str = "0x00020000";
    const PTRACE_ATTACH_INIT: &str = "16, 1, 0, 0";

    #[test]
    fn control_an_escape_class_call_is_survivable_with_the_filter_off() {
        let done = call_libc(
            crate::sandbox::run::Confinement::standard().without_isolation(),
            "unshare",
            CLONE_NEWNS,
        );
        assert_eq!(done.signal, None, "nothing should have killed it");
        assert!(
            String::from_utf8_lossy(&done.stdout).contains("survived"),
            "the control must reach the print or the kill below proves nothing: {}",
            String::from_utf8_lossy(&done.stderr)
        );
    }

    #[test]
    fn an_escape_class_call_kills_the_process_with_sigsys() {
        let done = call_libc(
            crate::sandbox::run::Confinement::standard(),
            "unshare",
            CLONE_NEWNS,
        );
        assert!(
            done.signal == Some(libc::SIGSYS),
            "expected SIGSYS, got signal {:?} exit {:?}: {}{}",
            done.signal,
            done.exit_code,
            String::from_utf8_lossy(&done.stdout),
            String::from_utf8_lossy(&done.stderr)
        );
        assert!(
            !String::from_utf8_lossy(&done.stdout).contains("survived"),
            "the process ran past the blocked call"
        );
    }

    #[test]
    fn a_soft_error_call_is_refused_without_killing_the_process() {
        let done = call_libc(
            crate::sandbox::run::Confinement::standard(),
            "ptrace",
            PTRACE_ATTACH_INIT,
        );
        assert_eq!(
            done.signal, None,
            "`ptrace` is a soft error — killing it breaks the no-crash promise"
        );
        assert!(
            String::from_utf8_lossy(&done.stdout).contains("survived"),
            "the process did not carry on past the refusal: {}",
            String::from_utf8_lossy(&done.stderr)
        );
    }

    fn covered_with_network() -> Vec<&'static str> {
        network_numbers()
            .into_iter()
            .map(|(name, _, _)| name)
            .collect()
    }
}

#[cfg(test)]
mod sibling_road_gates {
    #[test]
    fn deny_network_refuses_every_io_uring_entry() {
        for filter in [super::filter_for(super::Options::standard().without_network()), super::network_confinement_filter()] {
            for nr in [libc::SYS_io_uring_setup, libc::SYS_io_uring_enter, libc::SYS_io_uring_register] {
                assert!(filter.refuses_syscall(nr), "deny_network lets io_uring syscall {nr} through");
            }
        }
    }

    #[test]
    fn standard_refuses_the_new_mount_api() {
        let filter = super::filter_for(super::Options::standard());
        for nr in [libc::SYS_fsopen, libc::SYS_fsconfig, libc::SYS_fsmount, libc::SYS_fspick, libc::SYS_mount_setattr] {
            assert!(filter.refuses_syscall(nr), "standard filter lets mount syscall {nr} through");
        }
    }

    #[test]
    fn standard_clone3_returns_enosys_for_the_clone_fallback() {
        let filter = super::program(super::Options::standard());
        assert_eq!(super::run_the_program(&filter, super::EXPECTED_ARCH, libc::SYS_clone3 as u32), super::SECCOMP_RET_ERRNO | libc::ENOSYS as u32);
    }
}

#[cfg(test)]
mod cross_boundary_gates {
    #[test]
    fn standard_denies_cross_process_handles_and_async_rings() {
        let measured = std::time::Instant::now();
        for options in [super::Options::standard(), super::Options::standard().without_network()] {
            let filter = super::filter_for(options);
            for nr in [libc::SYS_userfaultfd, libc::SYS_process_vm_readv, libc::SYS_process_vm_writev, libc::SYS_pidfd_getfd, libc::SYS_open_by_handle_at, libc::SYS_io_uring_setup, libc::SYS_io_uring_enter, libc::SYS_io_uring_register] {
                assert!(filter.refuses_syscall(nr), "standard filter permits cross-boundary syscall {nr}");
            }
            for nr in [libc::SYS_read, libc::SYS_write, libc::SYS_getpid, libc::SYS_socket] {
                if options.deny_network && nr == libc::SYS_socket { continue; }
                assert!(!filter.refuses_syscall(nr), "ordinary syscall {nr} was refused");
            }
        }
        eprintln!("measured cross-boundary instructions with ordinary syscall controls in {:?}", measured.elapsed());
    }
}

#[cfg(test)]
mod shared_ipc_gates {
    #[test]
    fn a_shared_host_ipc_filter_refuses_every_shared_ipc_entry() {
        let measured = std::time::Instant::now();
        for options in [super::Options::standard(), super::Options::standard().without_network()] {
            let filter = super::filter_for(super::Options { deny_host_ipc: true, ..options });
            for nr in [libc::SYS_shmget, libc::SYS_shmat, libc::SYS_shmctl, libc::SYS_shmdt, libc::SYS_msgget, libc::SYS_msgsnd, libc::SYS_msgrcv, libc::SYS_msgctl, libc::SYS_semget, libc::SYS_semop, libc::SYS_semtimedop, libc::SYS_semctl] {
                assert!(filter.refuses_syscall(nr), "standard filter permits shared IPC syscall {nr}");
            }
            for nr in [libc::SYS_read, libc::SYS_write, libc::SYS_mmap, libc::SYS_futex] {
                assert!(!filter.refuses_syscall(nr), "ordinary local syscall {nr} was refused");
            }
        }
        let selective = super::host_ipc_confinement_filter();
        for (_, nr, _) in super::host_ipc_numbers() {
            assert!(selective.refuses_syscall(nr), "a selective automatic boundary lost IPC syscall {nr}");
        }
        let private = super::filter_for(super::Options::standard());
        for (_, nr, _) in super::host_ipc_numbers() {
            assert!(!private.refuses_syscall(nr), "a private IPC namespace lost syscall {nr}");
        }
        eprintln!("measured shared IPC instructions and ordinary local controls in {:?}", measured.elapsed());
    }
}

#[cfg(test)]
mod privilege_mode_gates {
    #[test]
    fn every_mode_road_refuses_privilege_bits_and_keeps_ordinary_modes() {
        let measured = std::time::Instant::now();
        let mut calls = vec![(libc::SYS_fchmod, 1usize, None), (libc::SYS_fchmodat, 2usize, None), (libc::SYS_fchmodat2, 2usize, None), (libc::SYS_openat, 3usize, Some(2usize)), (libc::SYS_mknodat, 2usize, None)];
        #[cfg(target_arch = "x86_64")]
        calls.extend([(libc::SYS_chmod, 1, None), (libc::SYS_creat, 1, None), (libc::SYS_open, 2, Some(1)), (libc::SYS_mknod, 1, None)]);
        for options in [super::Options::standard(), super::Options::standard().without_network()] {
            let filter = super::program(options);
            for &(nr, at, flags) in &calls {
                for mode in [0o4750, 0o2750, 0o6750] {
                    let mut arguments = [0; 6]; arguments[at] = mode;
                    if let Some(flags) = flags { arguments[flags] = libc::O_CREAT as u32; }
                    assert_eq!(super::run_with_arguments(&filter, super::EXPECTED_ARCH, nr as u32, arguments), super::SECCOMP_RET_ERRNO | libc::EPERM as u32, "privilege mode {mode:o} passed syscall {nr}");
                }
                for mode in [0o600, 0o750, 0o1777] {
                    let mut arguments = [0; 6]; arguments[at] = mode;
                    if let Some(flags) = flags { arguments[flags] = libc::O_CREAT as u32; }
                    assert_eq!(super::run_with_arguments(&filter, super::EXPECTED_ARCH, nr as u32, arguments), super::SECCOMP_RET_ALLOW, "ordinary mode {mode:o} failed syscall {nr}");
                }
                if let Some(flags) = flags {
                    for creation in [0, libc::O_DIRECTORY, libc::O_CREAT, libc::O_TMPFILE] {
                        let mut arguments = [0; 6]; arguments[at] = 0o6750; arguments[flags] = creation as u32;
                        let expected = if creation == 0 || creation == libc::O_DIRECTORY { super::SECCOMP_RET_ALLOW } else { super::SECCOMP_RET_ERRNO | libc::EPERM as u32 };
                        assert_eq!(super::run_with_arguments(&filter, super::EXPECTED_ARCH, nr as u32, arguments), expected, "open flags {creation:o} failed syscall {nr}");
                    }
                }
            }
            assert_eq!(super::run_with_arguments(&filter, super::EXPECTED_ARCH, libc::SYS_openat2 as u32, [0; 6]), super::SECCOMP_RET_ERRNO | libc::ENOSYS as u32);
        }
        eprintln!("measured every chmod-family mode operand with ordinary-mode controls in {:?}", measured.elapsed());
    }
}

#[cfg(test)]
mod waiver_mode_gates {
    #[test]
    fn each_confinement_program_sizes_mode_guards_and_preserves_its_policy() {
        let measured = std::time::Instant::now();
        for (name, prepared, blocked) in [
            ("IPC", super::host_ipc_confinement_filter(), super::host_ipc_numbers()),
            ("network", super::network_confinement_filter(), super::network_numbers_a_local_pair_survives()),
            ("local services", super::local_services_confinement_filter(), super::network_numbers().into_iter().filter(|(name, _, _)| name.starts_with("io_uring_")).collect()),
        ] {
            let filter = &prepared.filter;
            assert_eq!(2 + usize::from(filter[1].jf), filter.len() - 1, "{name} architecture jump misses the kill return");
            for (index, instruction) in filter.iter().enumerate() {
                if matches!(instruction.code, super::BPF_JMP_JEQ_K | super::BPF_JMP_JSET_K) {
                    for offset in [instruction.jt, instruction.jf] {
                        assert!(index + 1 + usize::from(offset) < filter.len(), "{name} branch at {index} leaves the program");
                    }
                }
            }
            assert_eq!(super::run_with_arguments(filter, super::EXPECTED_ARCH ^ 1, libc::SYS_getpid as u32, [0; 6]), super::SECCOMP_RET_KILL_PROCESS, "{name} architecture jump is mis-sized");
            for (_, nr, _) in &blocked {
                assert_eq!(super::run_with_arguments(filter, super::EXPECTED_ARCH, *nr as u32, [0; 6]), super::SECCOMP_RET_ERRNO | libc::EPERM as u32, "{name} policy jump is mis-sized for {nr}");
            }
            assert_eq!(super::run_with_arguments(filter, super::EXPECTED_ARCH, libc::SYS_getpid as u32, [0; 6]), super::SECCOMP_RET_ALLOW, "{name} ordinary syscall reaches the wrong return");
            let mut calls = vec![(libc::SYS_fchmod, 1usize, None), (libc::SYS_fchmodat, 2usize, None), (libc::SYS_fchmodat2, 2usize, None), (libc::SYS_openat, 3usize, Some(2usize)), (libc::SYS_mknodat, 2usize, None)];
            #[cfg(target_arch = "x86_64")]
            calls.extend([(libc::SYS_chmod, 1, None), (libc::SYS_creat, 1, None), (libc::SYS_open, 2, Some(1)), (libc::SYS_mknod, 1, None)]);
            for (nr, at, flags) in calls {
                for mode in [0o4755, 0o2755, 0o6755, 0o755, 0o1777] {
                    let mut arguments = [0; 6];
                    arguments[at] = mode;
                    if let Some(at) = flags { arguments[at] = libc::O_CREAT as u32; }
                    let expected = if mode & 0o6000 != 0 { super::SECCOMP_RET_ERRNO | libc::EPERM as u32 } else { super::SECCOMP_RET_ALLOW };
                    assert_eq!(super::run_with_arguments(filter, super::EXPECTED_ARCH, nr as u32, arguments), expected, "{name} mode {mode:o} syscall {nr}");
                }
                if let Some(at) = flags {
                    let mut arguments = [0; 6];
                    arguments[at] = 0;
                    arguments[if nr == libc::SYS_openat { 3 } else { 2 }] = 0o6755;
                    assert_eq!(super::run_with_arguments(filter, super::EXPECTED_ARCH, nr as u32, arguments), super::SECCOMP_RET_ALLOW, "{name} read-only open treated unused mode as creation");
                }
            }
            assert_eq!(super::run_with_arguments(filter, super::EXPECTED_ARCH, libc::SYS_openat2 as u32, [0; 6]), super::SECCOMP_RET_ERRNO | libc::ENOSYS as u32, "{name} openat2 fallback absent");
            eprintln!("measured {name} mode operands and policy jump sizing");
        }
        eprintln!("waiver mode program gates measured in {:?}", measured.elapsed());
    }
}
