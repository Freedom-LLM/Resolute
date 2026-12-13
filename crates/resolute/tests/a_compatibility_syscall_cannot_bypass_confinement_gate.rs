#[test]
#[cfg(target_arch = "x86_64")]
fn every_filter_refuses_the_compatibility_syscall_namespace() {
    use resolute::sandbox::seccomp::{Options, filter_for};
    let mut failures = Vec::new();
    for deny_network in [false, true] {
        for deny_subprocess in [false, true] {
            let options = Options { deny_network, deny_subprocess, ..Options::standard() };
            let filter = filter_for(options);
            for number in [libc::SYS_read, libc::SYS_ptrace, libc::SYS_socket, 512, 547] {
                if !filter.refuses_syscall(number | 0x4000_0000) {
                    failures.push(format!("{options:?}: {number}"));
                }
            }
            if !deny_subprocess { assert!(!filter.refuses_syscall(libc::SYS_read)); }
        }
    }
    assert!(failures.is_empty(), "compatibility calls allowed: {failures:?}");
}

#[test]
#[cfg(target_arch = "x86_64")]
fn each_installed_filter_preserves_native_reads_and_kills_bit_thirty() {
    struct Tree(std::path::PathBuf);
    impl Drop for Tree { fn drop(&mut self) { std::fs::remove_dir_all(&self.0).unwrap(); } }
    let tree=Tree(resolute::storage::scratch::root().join(format!("compatibility-runtime-{}",std::process::id())));
    std::fs::create_dir_all(&tree.0).unwrap();
    for deny_network in [false,true] {
        for deny_subprocess in [false,true] {
            let mut confinement=resolute::sandbox::run::Confinement::standard();
            confinement.deny_network=deny_network;
            confinement.deny_subprocess=deny_subprocess;
            confinement.egress_bridge=false;
            confinement.own_tree=false;
            confinement.wall_time_secs=5;
            for (command,killed) in [("import pathlib\nprint(pathlib.Path('control').read_text())",false),("import ctypes\nctypes.CDLL(None).syscall(0x40000000, -1, 0, 0)\nprint('returned')",true)] {
                std::fs::write(tree.0.join("control"),"native read").unwrap();
                let output=resolute::sandbox::run::confined("python3",&["-c",command],&tree.0,confinement,&resolute::security::egress::Allowlist::nothing()).unwrap();
                if killed {
                    assert_eq!(output.signal,Some(libc::SIGSYS),"network={deny_network}, subprocess={deny_subprocess}, stderr={}",String::from_utf8_lossy(&output.stderr));
                } else {
                    assert_eq!(output.exit_code,Some(0),"{}",String::from_utf8_lossy(&output.stderr));
                    assert_eq!(String::from_utf8(output.stdout).unwrap(),"native read\n");
                }
            }
        }
    }
}
