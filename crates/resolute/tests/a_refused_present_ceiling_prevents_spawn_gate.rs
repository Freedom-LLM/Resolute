#[path = "common/enforcement.rs"]
mod enforcement;

use resolute::sandbox::{cgroup, run, DEFAULT_LIMITS};

#[test]
fn a_present_ceiling_that_refuses_its_value_prevents_the_spawn() {
    let Some(delegation) = cgroup::delegation() else {
        enforcement::stood_down(
            "a ceiling the kernel provides and refuses",
            Some("this host delegates no cgroup controllers, so there is no real cpu.max to refuse a value"),
            "crates/resolute/ops/verify-sandbox-in-container.sh",
        );
        return;
    };
    assert!(delegation.controllers.cpu, "the drive requires the real cpu controller");
    let probe = delegation.root.join(format!("ceiling-control-{}", std::process::id()));
    std::fs::create_dir(&probe).unwrap();
    let file = probe.join("cpu.max");
    assert!(file.exists(), "the kernel did not provide cpu.max");
    std::fs::write(&file, "100000 100000").expect("a valid ceiling must take");
    let kernel_refusal = std::fs::write(&file, "0 100000").expect_err("the kernel accepted a zero cpu quota");
    eprintln!("present={} valid={} refused={kernel_refusal}", file.display(), std::fs::read_to_string(&file).unwrap().trim());
    std::fs::remove_dir(&probe).unwrap();
    let root = resolute::storage::scratch::root().join(format!("ceiling-spawn-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    for (cpu, marker) in [(100, "ran"), (0, "refused")] {
        let confinement = run::Confinement {
            limits: resolute::sandbox::ResourceLimits { cpu_percent: cpu, ..DEFAULT_LIMITS },
            wall_time_secs: 5,
            seccomp: true,
            no_new_privs: true,
            deny_network: true,
            deny_subprocess: false,
            evidence: false, protect_git_automation: true,
            egress_bridge: false,
            own_tree: false,
            messages_in_english: false,
        };
        let command = format!("printf executed > {marker}");
        let result = run::confined("/bin/sh", &["-c", &command], &root, confinement, &Default::default());
        if cpu == 0 {
            let error = match result { Err(error) => error, Ok(_) => panic!("spawn proceeded with a refused cpu.max ceiling") };
            eprintln!("spawn refusal: {error}");
            assert!(error.to_string().contains("cpu.max") && error.to_string().contains("refusing to start"), "the refusal did not name the ceiling: {error}");
            assert!(!root.join(marker).exists(), "the refused process wrote its marker");
        } else {
            let output = result.expect("the valid-ceiling control did not start");
            assert_eq!(output.exit_code, Some(0));
            assert_eq!(std::fs::read_to_string(root.join(marker)).unwrap(), "executed");
        }
    }
    std::fs::remove_dir_all(root).unwrap();
}
