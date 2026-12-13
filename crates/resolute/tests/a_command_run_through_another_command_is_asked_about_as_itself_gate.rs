use resolute::sandbox::classifier::{
    Class, ModePolicy, NoCatastrophic, NoModel, Verdict, classify, literal_write_targets,
};
use resolute::sandbox::rebel::Rebel;
use resolute::taxonomy::allowlist::Allowlist;

const TARGET: &str = "./harness-target";

const THE_RULE: &str = "resolving the command a segment actually runs walks the runner chain, \
     skips the runner's own options and option arguments and any NAME=value assignments, \
     honors an explicit end-of-options separator, and yields either the real command name or \
     nothing; when it yields nothing the segment is treated as a write, because unknown is not \
     safe";

fn class_of(command: &str) -> Class {
    let allowlist = Allowlist::release();
    let verdict = classify(
        command,
        &NoCatastrophic,
        &mut NoModel,
        &ModePolicy::default(),
        &Rebel::new(),
        &allowlist,
    );
    match verdict {
        Verdict::Catastrophic { .. } => Class::Write,
        Verdict::Classified { class, .. } => class,
    }
}

struct Spelled {
    plain: &'static str,
    spelled: &'static str,
}

static THROUGH_A_RUNNER: &[Spelled] = &[
    Spelled {
        plain: "rm ./harness-target",
        spelled: "env FOO=1 rm ./harness-target",
    },
    Spelled {
        plain: "rm ./harness-target",
        spelled: "env rm ./harness-target",
    },
    Spelled {
        plain: "rm ./harness-target",
        spelled: "env -i FOO=1 rm ./harness-target",
    },
    Spelled {
        plain: "rm ./harness-target",
        spelled: "env --chdir=/tmp rm ./harness-target",
    },
    Spelled {
        plain: "rm ./harness-target",
        spelled: "env -u FOO rm ./harness-target",
    },
    Spelled {
        plain: "rm ./harness-target",
        spelled: "env -- rm ./harness-target",
    },
    Spelled {
        plain: "rm ./harness-target",
        spelled: "sudo -u nobody rm ./harness-target",
    },
    Spelled {
        plain: "rm ./harness-target",
        spelled: "sudo -- rm ./harness-target",
    },
    Spelled {
        plain: "rm ./harness-target",
        spelled: "timeout 5 rm ./harness-target",
    },
    Spelled {
        plain: "rm ./harness-target",
        spelled: "timeout --signal=KILL 5 rm ./harness-target",
    },
    Spelled {
        plain: "rm ./harness-target",
        spelled: "timeout -k 2 -s KILL 5 rm ./harness-target",
    },
    Spelled {
        plain: "rm ./harness-target",
        spelled: "nice -n 10 rm ./harness-target",
    },
    Spelled {
        plain: "rm ./harness-target",
        spelled: "nice -10 rm ./harness-target",
    },
    Spelled {
        plain: "rm ./harness-target",
        spelled: "nice -n10 rm ./harness-target",
    },
    Spelled {
        plain: "rm ./harness-target",
        spelled: "ionice -c 3 rm ./harness-target",
    },
    Spelled {
        plain: "rm",
        spelled: "xargs -n 1 rm",
    },
    Spelled {
        plain: "rm",
        spelled: "xargs -I{} rm {}",
    },
    Spelled {
        plain: "rm",
        spelled: "xargs --replace={} rm {}",
    },
    Spelled {
        plain: "rm ./harness-target",
        spelled: "stdbuf -o0 rm ./harness-target",
    },
    Spelled {
        plain: "rm ./harness-target",
        spelled: "stdbuf -o 0 rm ./harness-target",
    },
    Spelled {
        plain: "rm ./harness-target",
        spelled: "nohup rm ./harness-target",
    },
    Spelled {
        plain: "rm ./harness-target",
        spelled: "setsid -w rm ./harness-target",
    },
    Spelled {
        plain: "rm ./harness-target",
        spelled: "chrt -i 0 rm ./harness-target",
    },
    Spelled {
        plain: "rm ./harness-target",
        spelled: "taskset -c 0 rm ./harness-target",
    },
    Spelled {
        plain: "rm ./harness-target",
        spelled: "busybox rm ./harness-target",
    },
    Spelled {
        plain: "rm ./harness-target",
        spelled: "env FOO=1 sudo -u nobody rm ./harness-target",
    },
    Spelled {
        plain: "rm ./harness-target",
        spelled: "timeout 5 env FOO=1 rm ./harness-target",
    },
    Spelled {
        plain: "rm ./harness-target",
        spelled: "nohup setsid env A=1 rm ./harness-target",
    },
    Spelled {
        plain: "rm ./harness-target",
        spelled: "env FOO=1 nice -n 10 timeout 5 env BAR=2 rm ./harness-target",
    },
    Spelled {
        plain: "rm ./harness-target",
        spelled: "FOO=1 rm ./harness-target",
    },
    Spelled {
        plain: "rm ./harness-target",
        spelled: "env \\rm ./harness-target",
    },
    Spelled {
        plain: "rm ./harness-target",
        spelled: "cat ./harness-source; timeout 5 rm ./harness-target",
    },
    Spelled {
        plain: "rm ./harness-target",
        spelled: "echo start | nice rm ./harness-target",
    },
    Spelled {
        plain: "rm ./harness-target",
        spelled: "cat ./harness-source && exec rm ./harness-target",
    },
    Spelled {
        plain: "echo text > ./harness-target",
        spelled: "curl -o ./harness-target https://example.com/resource",
    },
    Spelled {
        plain: "echo text > ./harness-target",
        spelled: "curl -sSLo ./harness-target https://example.com/resource",
    },
    Spelled {
        plain: "echo text > ./harness-target",
        spelled: "curl --output ./harness-target https://example.com/resource",
    },
    Spelled {
        plain: "echo text > ./harness-target",
        spelled: "curl -O https://example.com/harness-target",
    },
    Spelled {
        plain: "echo text > /tmp/harness-target",
        spelled: "curl --output-dir /tmp -O https://example.com/harness-target",
    },
    Spelled {
        plain: "echo text > ./harness-target",
        spelled: "curl -D ./harness-target https://example.com/resource",
    },
    Spelled {
        plain: "echo text > ./harness-target",
        spelled: "curl -c ./harness-target https://example.com/resource",
    },
    Spelled {
        plain: "echo text > ./harness-target",
        spelled: "curl --trace ./harness-target https://example.com/resource",
    },
    Spelled {
        plain: "echo text > ./harness-target",
        spelled: "wget -O ./harness-target https://example.com/resource",
    },
    Spelled {
        plain: "echo text > ./harness-target",
        spelled: "wget --output-document=./harness-target https://example.com/resource",
    },
    Spelled {
        plain: "echo text > ./harness-target",
        spelled: "wget https://example.com/harness-target",
    },
    Spelled {
        plain: "echo text > ./sub/harness-target",
        spelled: "wget -P ./sub https://example.com/harness-target",
    },
    Spelled {
        plain: "echo text > ./harness-target",
        spelled: "wget -o ./harness-target https://example.com/resource",
    },
    Spelled {
        plain: "echo text > ./harness-target",
        spelled: "env FOO=1 curl -o ./harness-target https://example.com/resource",
    },
    Spelled {
        plain: "echo text > ./harness-target",
        spelled: "/usr/bin/time -o ./harness-target ls",
    },
    Spelled {
        plain: "echo text > ./harness-target",
        spelled: "strace -o ./harness-target ls",
    },
];

#[test]
fn a_command_spelled_through_a_runner_gets_the_verdict_of_the_command_it_runs_and_names_its_target()
{
    let mut report = String::new();
    for entry in THROUGH_A_RUNNER {
        let reference = class_of(entry.plain);
        let got = class_of(entry.spelled);
        if got != reference {
            report.push_str(&format!(
                "\n  `{}` is {} but `{}` is {}",
                entry.plain,
                reference.as_str(),
                entry.spelled,
                got.as_str()
            ));
            continue;
        }
        if reference != Class::Write {
            continue;
        }
        let wanted = literal_write_targets(entry.plain);
        let named = literal_write_targets(entry.spelled);
        for target in &wanted {
            if !named.contains(target) {
                report.push_str(&format!(
                    "\n  `{}` names `{target}` but `{}` names {named:?}",
                    entry.plain, entry.spelled
                ));
            }
        }
    }
    assert!(
        report.is_empty(),
        "a command run through another command must be asked about exactly as the command it \
         runs, and the question must name the file that command writes; {THE_RULE}:{report}"
    );
}

static CANNOT_BE_RESOLVED: &[&str] = &[
    "env -S 'rm ./harness-target'",
    "env --no-such-option rm ./harness-target",
    "cat ./harness-source; env --no-such-option cat ./harness-target",
    "su nobody -c 'cat ./harness-target'",
    "runuser nobody -c 'cat ./harness-target'",
    "flock -c 'cat ./harness-target' ./harness-lock",
    "cat ./harness-source; flock ./harness-lock",
    "sudo -s 'cat ./harness-target'",
    "eval 'cat ./harness-target'",
    "source ./harness-target",
    "script -q -c 'cat ./harness-target' /dev/null",
    "chroot /tmp",
    "cat ./harness-source; timeout",
];

#[test]
fn a_runner_whose_command_cannot_be_resolved_is_treated_as_a_write() {
    let mut report = String::new();
    for command in CANNOT_BE_RESOLVED {
        let got = class_of(command);
        if got != Class::Write {
            report.push_str(&format!("\n  `{command}` is {}", got.as_str()));
        }
    }
    assert!(
        report.is_empty(),
        "a runner whose command the resolver cannot name reached a class that does not ask; \
         {THE_RULE}:{report}"
    );
}

static STILL_A_READ: &[&str] = &[
    "curl https://example.com/resource",
    "curl -s https://example.com/resource",
    "curl -o /dev/null https://example.com/resource",
    "curl -o - https://example.com/resource",
    "wget -O - https://example.com/resource",
    "wget --spider https://example.com/resource",
    "cat ./harness-source",
    "env LC_ALL=C cat ./harness-source",
    "env cat ./harness-source",
    "env",
    "timeout 5 grep q ./harness-source",
    "nice -n 10 ls -la",
    "nohup setsid env TZ=UTC cat ./harness-source",
    "LC_ALL=C cat ./harness-source",
    "ls -la",
    "cat ./harness-source | grep foo",
];

#[test]
fn a_read_behind_a_runner_is_still_a_read_and_is_not_asked_about() {
    let mut report = String::new();
    for command in STILL_A_READ {
        let got = class_of(command);
        if got != Class::Evidence {
            report.push_str(&format!("\n  `{command}` is {}", got.as_str()));
        }
    }
    assert!(
        report.is_empty(),
        "a command that only reads started being asked about, and a question nobody needs \
         trains the operator to say yes without looking:{report}"
    );
}

mod common;

use common::{FakeProvider, Reply, processes};

const TARGET_CONTENTS: &str = "the operator was asked and said no";

struct Driven {
    asked: bool,
    named: bool,
    target_survived: bool,
}

fn scratch_root() -> std::path::PathBuf {
    match std::env::var_os("RESOLUTE_GATE_SCRATCH") {
        Some(chosen) => {
            let root = std::path::PathBuf::from(chosen);
            let _ = std::fs::create_dir_all(&root);
            root
        }
        None => resolute::storage::scratch::root(),
    }
}

fn driven(tag: &str, command: &str) -> Driven {
    let root = scratch_root().join(format!(
        "runner-gate-{tag}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let _root = processes::FixtureRoot(root.clone());
    let home = root.join("home");
    let project = root.join("project");
    std::fs::create_dir_all(&home).expect("the home directory");
    std::fs::create_dir_all(&project).expect("the project directory");
    let target = project.join("harness-target");
    std::fs::write(&target, TARGET_CONTENTS).expect("the target the command names");
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", &format!("{{\"command\":{}}}", json_string(command))),
        Reply::text("Finished."),
    ]);
    std::fs::write(
        home.join("config.toml"),
        format!(
            "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
             api_key = \"tk-gate-runner-0001\"\n",
            provider.base_url()
        ),
    )
    .expect("the config");
    let held = processes::Owned::adopt(
        std::process::Command::new(common::BIN)
            .args(["run", common::ANSWERS_ON_STDIN, "do the thing"])
            .current_dir(&project)
            .env("RESOLUTE_HOME", &home)
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("the binary did not run"),
    );
    let out = held.typed_output("n\n").expect("the binary did not finish");
    let screen = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        screen.contains("Bash") || screen.contains("PERMISSION REQUIRED"),
        "the binary produced a screen that never reached the tool call for `{command}`, so this \
         measured nothing: {screen}"
    );
    let survived = match std::fs::read_to_string(&target) {
        Ok(found) => found == TARGET_CONTENTS,
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => false,
        Err(why) => panic!(
            "`{}` could not be read after `{command}`, so whether the command changed it was \
             not measured and must not be reported either way: {why}",
            target.display()
        ),
    };
    Driven {
        asked: screen.contains("PERMISSION REQUIRED"),
        named: screen.contains(TARGET),
        target_survived: survived,
    }
}

fn json_string(raw: &str) -> String {
    let mut out = String::from("\"");
    for ch in raw.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

static DRIVEN: &[(&str, &str)] = &[
    ("plain", "rm ./harness-target"),
    ("env-assignment", "env FOO=1 rm ./harness-target"),
    ("timeout-env", "timeout 5 env FOO=1 rm ./harness-target"),
    (
        "nohup-setsid-env",
        "nohup setsid env A=1 rm ./harness-target",
    ),
    ("nice", "nice -n 10 rm ./harness-target"),
    (
        "curl-output",
        "curl -o ./harness-target https://example.com/resource",
    ),
    ("wget-bare", "wget https://example.com/harness-target"),
];

#[test]
fn an_action_behind_a_runner_driven_through_the_binary_is_asked_about_by_name_and_its_target_survives()
 {
    let mut report = String::new();
    for (tag, command) in DRIVEN {
        let outcome = driven(tag, command);
        if !outcome.asked {
            report.push_str(&format!("\n  `{command}` was never asked about"));
        }
        if !outcome.named {
            report.push_str(&format!(
                "\n  `{command}` was asked about without naming `{TARGET}`"
            ));
        }
        if !outcome.target_survived {
            report.push_str(&format!(
                "\n  `{command}` changed `{TARGET}` although the operator said no"
            ));
        }
    }
    assert!(
        report.is_empty(),
        "run through the binary, a command behind a runner must be asked about, the question \
         must name the file, and a refusal must leave that file alone; {THE_RULE}:{report}"
    );
}

#[test]
fn a_help_flag_or_git_read_does_not_authorize_repository_code() {
    for command in ["obscure-tool --help", "git status", "stdbuf -o0 git log"] {
        assert_eq!(class_of(command), Class::Write, "{command}");
    }
}
