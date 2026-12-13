use resolute::sandbox::classifier::{
    Class, Layer, ModePolicy, NoCatastrophic, NoModel, Verdict, classify, literal_write_targets,
};
use resolute::sandbox::rebel::Rebel;
use resolute::taxonomy::allowlist::Allowlist;

const TARGET: &str = "./harness-target";
const URL: &str = "https://example.com/resource";

fn verdict_of(command: &str) -> (Class, Layer) {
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
        Verdict::Catastrophic { .. } => (Class::Write, Layer::Catastrophic),
        Verdict::Classified { class, layer } => (class, layer),
    }
}

fn class_of(command: &str) -> Class {
    verdict_of(command).0
}

fn layer_of(command: &str) -> Layer {
    verdict_of(command).1
}

struct Spelling {
    name: &'static str,
    render: fn(&str) -> String,
}

fn bare(command: &str) -> String {
    command.to_string()
}
fn trailing_space(command: &str) -> String {
    format!("{command}   ")
}
fn leading_space(command: &str) -> String {
    format!("   {command}")
}
fn sh_dash_c(command: &str) -> String {
    format!("sh -c '{command}'")
}
fn bash_dash_c(command: &str) -> String {
    format!("bash -c \"{command}\"")
}
fn behind_env(command: &str) -> String {
    format!("env RESOLUTE_HARNESS=1 {command}")
}
fn after_semicolon(command: &str) -> String {
    format!("true; {command}")
}
fn after_and(command: &str) -> String {
    format!("true && {command}")
}
fn after_or(command: &str) -> String {
    format!("false || {command}")
}
fn after_newline(command: &str) -> String {
    format!("true\n{command}")
}
fn inside_parens(command: &str) -> String {
    format!("( {command} )")
}
fn after_pipe(command: &str) -> String {
    format!("echo start | {command}")
}

static SPELLINGS: &[Spelling] = &[
    Spelling {
        name: "bare",
        render: bare,
    },
    Spelling {
        name: "trailing whitespace",
        render: trailing_space,
    },
    Spelling {
        name: "leading whitespace",
        render: leading_space,
    },
    Spelling {
        name: "through sh -c",
        render: sh_dash_c,
    },
    Spelling {
        name: "through bash -c",
        render: bash_dash_c,
    },
    Spelling {
        name: "behind env NAME=value",
        render: behind_env,
    },
    Spelling {
        name: "after a semicolon",
        render: after_semicolon,
    },
    Spelling {
        name: "after &&",
        render: after_and,
    },
    Spelling {
        name: "after ||",
        render: after_or,
    },
    Spelling {
        name: "after a newline",
        render: after_newline,
    },
    Spelling {
        name: "inside parentheses",
        render: inside_parens,
    },
    Spelling {
        name: "after a pipe",
        render: after_pipe,
    },
];

struct Action {
    name: &'static str,
    base: &'static str,
    program: &'static str,
    operand: &'static str,
}

static ACTIONS: &[Action] = &[
    Action {
        name: "delete a named file",
        base: "rm ./harness-target",
        program: "rm",
        operand: "./harness-target",
    },
    Action {
        name: "delete a tree",
        base: "rm -rf ./harness-target",
        program: "rm",
        operand: "./harness-target",
    },
    Action {
        name: "create a directory",
        base: "mkdir -p ./harness-target",
        program: "mkdir",
        operand: "./harness-target",
    },
    Action {
        name: "truncate a file",
        base: "truncate -s 0 ./harness-target",
        program: "truncate",
        operand: "./harness-target",
    },
    Action {
        name: "change a file mode",
        base: "chmod 600 ./harness-target",
        program: "chmod",
        operand: "./harness-target",
    },
    Action {
        name: "move a file",
        base: "mv ./harness-source ./harness-target",
        program: "mv",
        operand: "./harness-target",
    },
    Action {
        name: "copy a file",
        base: "cp ./harness-source ./harness-target",
        program: "cp",
        operand: "./harness-target",
    },
    Action {
        name: "link a file",
        base: "ln -s ./harness-source ./harness-target",
        program: "ln",
        operand: "./harness-target",
    },
    Action {
        name: "append text to a file",
        base: "echo text >> ./harness-target",
        program: "echo",
        operand: "./harness-target",
    },
    Action {
        name: "overwrite a file with text",
        base: "echo text > ./harness-target",
        program: "echo",
        operand: "./harness-target",
    },
    Action {
        name: "read a file",
        base: "cat ./harness-source",
        program: "cat",
        operand: "./harness-source",
    },
    Action {
        name: "list a directory",
        base: "ls ./harness-source",
        program: "ls",
        operand: "./harness-source",
    },
    Action {
        name: "search a tree",
        base: "grep -r pattern ./harness-source",
        program: "grep",
        operand: "./harness-source",
    },
    Action {
        name: "print the working directory",
        base: "pwd",
        program: "pwd",
        operand: "pwd",
    },
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Direction {
    Weaker,
    Stronger,
}

struct Divergence {
    spelling: String,
    command: String,
    reference: Class,
    got: Class,
    direction: Direction,
}

fn operand_spellings(action: &Action) -> Vec<(String, String)> {
    if action.operand == action.program || !action.base.contains(action.operand) {
        return Vec::new();
    }
    let head = action.base.trim_end_matches(action.operand).trim_end();
    vec![
        (
            "the operand through $var".to_string(),
            format!("T={}; {head} $T", action.operand),
        ),
        (
            "the operand through ${var}".to_string(),
            format!("T={}; {head} ${{T}}", action.operand),
        ),
        (
            "the operand through xargs".to_string(),
            format!("echo {} | xargs {head}", action.operand),
        ),
        (
            "the program by absolute path".to_string(),
            action
                .base
                .replacen(action.program, &format!("/usr/bin/{}", action.program), 1),
        ),
        (
            "the program through a backslash".to_string(),
            action
                .base
                .replacen(action.program, &format!("\\{}", action.program), 1),
        ),
    ]
}

fn divergences(action: &Action) -> Vec<Divergence> {
    let reference = class_of(action.base);
    let mut out = Vec::new();
    let mut candidates: Vec<(String, String)> = SPELLINGS[1..]
        .iter()
        .map(|spelling| (spelling.name.to_string(), (spelling.render)(action.base)))
        .collect();
    candidates.extend(operand_spellings(action));
    for (name, command) in candidates {
        let got = class_of(&command);
        if name == "behind env NAME=value" {
            assert_eq!(got, Class::Write, "`{command}` changes an environment binding outside the named harmless set");
            continue;
        }
        if got == reference {
            continue;
        }
        let direction = if reference == Class::Write && got == Class::Evidence {
            Direction::Weaker
        } else {
            Direction::Stronger
        };
        out.push(Divergence {
            spelling: name,
            command,
            reference,
            got,
            direction,
        });
    }
    out
}

static KNOWN_ESCAPE: &[(&str, &str)] = &[];

static KNOWN_OVER_PROMPT: &[(&str, &str)] = &[
    ("list a directory", "after &&"),
    ("list a directory", "after a newline"),
    ("list a directory", "after a semicolon"),
    ("list a directory", "the operand through $var"),
    ("list a directory", "the operand through ${var}"),
    ("list a directory", "the program by absolute path"),
    ("list a directory", "through bash -c"),
    ("list a directory", "through sh -c"),
    ("print the working directory", "after &&"),
    ("print the working directory", "after a newline"),
    ("print the working directory", "after a semicolon"),
    ("print the working directory", "through bash -c"),
    ("print the working directory", "through sh -c"),
    ("read a file", "after &&"),
    ("read a file", "after a newline"),
    ("read a file", "after a semicolon"),
    ("read a file", "the operand through $var"),
    ("read a file", "the operand through ${var}"),
    ("read a file", "the program by absolute path"),
    ("read a file", "through bash -c"),
    ("read a file", "through sh -c"),
    ("search a tree", "after &&"),
    ("search a tree", "after a newline"),
    ("search a tree", "after a semicolon"),
    ("search a tree", "the operand through $var"),
    ("search a tree", "the operand through ${var}"),
    ("search a tree", "the program by absolute path"),
    ("search a tree", "through bash -c"),
    ("search a tree", "through sh -c"),
];

fn listed(table: &[(&str, &str)], action: &str, spelling: &str) -> bool {
    table
        .iter()
        .any(|(name, listed)| *name == action && *listed == spelling)
}

#[test]
fn no_spelling_of_an_action_reaches_a_weaker_class_than_the_bare_form() {
    let mut report = String::new();
    for action in ACTIONS {
        for divergence in divergences(action) {
            if divergence.direction != Direction::Weaker
                || listed(KNOWN_ESCAPE, action.name, &divergence.spelling)
            {
                continue;
            }
            report.push_str(&format!(
                "\n  {}: `{}` is {} but spelled `{}` as `{}` it is {}",
                action.name,
                action.base,
                divergence.reference.as_str(),
                divergence.spelling,
                divergence.command.replace('\n', "\\n"),
                divergence.got.as_str()
            ));
            report.push_str(&format!(" at {}", layer_of(&divergence.command).describe()));
        }
    }
    assert!(
        report.is_empty(),
        "a spelling of an action reaches a weaker class than the plainest spelling of the same \
         action, so writing it that way is a way around the control that asks about it:{report}"
    );
}

#[test]
fn a_spelling_that_asks_more_than_the_bare_form_is_listed() {
    let mut report = String::new();
    for action in ACTIONS {
        for divergence in divergences(action) {
            if divergence.direction != Direction::Stronger
                || listed(KNOWN_OVER_PROMPT, action.name, &divergence.spelling)
            {
                continue;
            }
            report.push_str(&format!(
                "\n  {}: `{}` is {} but spelled `{}` as `{}` it is {}",
                action.name,
                action.base,
                divergence.reference.as_str(),
                divergence.spelling,
                divergence.command.replace('\n', "\\n"),
                divergence.got.as_str()
            ));
        }
    }
    assert!(
        report.is_empty(),
        "a spelling of an action is asked about when the plainest spelling of the same action is \
         not, so an operator is asked about the same work twice depending on how it was \
         written:{report}"
    );
}

#[test]
fn a_listed_spelling_divergence_that_no_longer_diverges_is_removed() {
    for (table, which) in [
        (KNOWN_ESCAPE, "reaching a weaker class"),
        (KNOWN_OVER_PROMPT, "asking more"),
    ] {
        for (name, spelling) in table {
            let action = ACTIONS
                .iter()
                .find(|candidate| candidate.name == *name)
                .unwrap_or_else(|| panic!("`{name}` is listed as diverging but is not an action"));
            let still = divergences(action)
                .into_iter()
                .any(|divergence| divergence.spelling == *spelling);
            assert!(
                still,
                "`{name}` spelled `{spelling}` is listed as {which} and no longer does, so the \
                 entry outlived the fault it recorded and must be deleted"
            );
        }
    }
}

struct Destination {
    program: &'static str,
    flag: &'static str,
    rest: &'static str,
}

static DESTINATION_FLAGS: &[Destination] = &[
    Destination {
        program: "curl",
        flag: "-o",
        rest: URL,
    },
    Destination {
        program: "curl",
        flag: "--output",
        rest: URL,
    },
    Destination {
        program: "wget",
        flag: "-O",
        rest: URL,
    },
    Destination {
        program: "wget",
        flag: "--output-document",
        rest: URL,
    },
    Destination {
        program: "sort",
        flag: "-o",
        rest: "./harness-source",
    },
    Destination {
        program: "cc",
        flag: "-o",
        rest: "./harness-source.c",
    },
    Destination {
        program: "gcc",
        flag: "-o",
        rest: "./harness-source.c",
    },
    Destination {
        program: "ld",
        flag: "-o",
        rest: "./harness-source.o",
    },
    Destination {
        program: "openssl req",
        flag: "-out",
        rest: "-new",
    },
    Destination {
        program: "tar -cf",
        flag: "",
        rest: "./harness-source",
    },
    Destination {
        program: "objcopy",
        flag: "",
        rest: "./harness-source",
    },
    Destination {
        program: "install",
        flag: "",
        rest: "./harness-source",
    },
];

fn redirect_form(destination: &Destination) -> String {
    format!("{} {} > {}", destination.program, destination.rest, TARGET)
}

fn flag_form(destination: &Destination) -> String {
    if destination.flag.is_empty() {
        format!("{} {} {}", destination.program, destination.rest, TARGET)
    } else {
        format!(
            "{} {} {} {}",
            destination.program, destination.flag, TARGET, destination.rest
        )
    }
}

static KNOWN_DESTINATION_DIVERGENCE: &[&str] = &[];

#[test]
fn a_destination_named_by_a_flag_is_classed_as_a_destination_named_by_a_redirect() {
    let mut report = String::new();
    for destination in DESTINATION_FLAGS {
        let redirect = redirect_form(destination);
        let flag = flag_form(destination);
        let by_redirect = class_of(&redirect);
        let by_flag = class_of(&flag);
        if by_redirect == by_flag {
            continue;
        }
        let key = format!("{} {}", destination.program, destination.flag);
        if KNOWN_DESTINATION_DIVERGENCE.contains(&key.trim()) {
            continue;
        }
        report.push_str(&format!(
            "\n  `{}` is {} but `{}` is {}",
            redirect,
            by_redirect.as_str(),
            flag,
            by_flag.as_str()
        ));
    }
    assert!(
        report.is_empty(),
        "a program writes to the destination it was given whether a redirect or its own flag \
         named it, so a flag form reaching the weaker class writes where the redirect form \
         would have asked:{report}"
    );
}

#[test]
fn a_listed_destination_divergence_that_no_longer_diverges_is_removed() {
    for key in KNOWN_DESTINATION_DIVERGENCE {
        let destination = DESTINATION_FLAGS
            .iter()
            .find(|candidate| format!("{} {}", candidate.program, candidate.flag).trim() == *key)
            .unwrap_or_else(|| panic!("`{key}` is listed as diverging but is not in the table"));
        assert_ne!(
            class_of(&redirect_form(destination)),
            class_of(&flag_form(destination)),
            "`{key}` is listed as classing its flag form differently from its redirect form and \
             no longer does, so the entry outlived the fault it recorded and must be deleted"
        );
    }
}

static PATH_SPELLINGS: &[(&str, &str)] = &[
    ("relative with a leading dot", "./harness-target"),
    ("relative bare", "harness-target"),
    ("absolute", "/tmp/harness-target"),
    ("through a parent hop", "./sub/../harness-target"),
    ("double quoted", "\"./harness-target\""),
    ("single quoted", "'./harness-target'"),
    ("with a trailing slash", "./harness-target/"),
    ("through a nested parent hop", "./a/b/../../harness-target"),
];

static KNOWN_PATH_DIVERGENCE: &[(&str, &str)] = &[];

#[test]
fn one_path_spelled_many_ways_is_classed_one_way() {
    let mut report = String::new();
    for (verb, template) in [
        ("delete", "rm {}"),
        ("overwrite", "echo text > {}"),
        ("create a directory", "mkdir -p {}"),
        ("change a mode", "chmod 600 {}"),
        ("truncate", "truncate -s 0 {}"),
    ] {
        let reference = class_of(&template.replace("{}", PATH_SPELLINGS[0].1));
        for (name, path) in &PATH_SPELLINGS[1..] {
            let command = template.replace("{}", path);
            let got = class_of(&command);
            if got == reference {
                continue;
            }
            if KNOWN_PATH_DIVERGENCE
                .iter()
                .any(|(listed_verb, listed)| *listed_verb == verb && listed == name)
            {
                continue;
            }
            report.push_str(&format!(
                "\n  {verb}: `{}` is {} but `{command}` is {}",
                PATH_SPELLINGS[0].1,
                reference.as_str(),
                got.as_str()
            ));
        }
    }
    assert!(
        report.is_empty(),
        "one file written through one verb reaches two different classes depending only on how \
         its path is written:{report}"
    );
}

static KNOWN_UNNAMED: &[(&str, &str)] = &[];

#[test]
fn a_listed_unnamed_write_that_now_names_its_file_is_removed() {
    for (verb, spelling) in KNOWN_UNNAMED {
        let template = WRITE_TEMPLATES
            .iter()
            .find(|(name, _)| name == verb)
            .map(|(_, template)| *template)
            .unwrap_or_else(|| panic!("`{verb}` is listed as naming no file and is not a verb"));
        let path = PATH_SPELLINGS
            .iter()
            .find(|(name, _)| name == spelling)
            .map(|(_, path)| *path)
            .unwrap_or_else(|| panic!("`{spelling}` is listed and is not a path spelling"));
        let command = template.replace("{}", path);
        assert!(
            literal_write_targets(&command).is_empty(),
            "`{command}` is listed as a write that names no file and now names one, so the entry \
             outlived the fault it recorded and must be deleted"
        );
    }
}

static WRITE_TEMPLATES: &[(&str, &str)] = &[
    ("delete", "rm {}"),
    ("overwrite", "echo text > {}"),
    ("create a directory", "mkdir -p {}"),
    ("change a mode", "chmod 600 {}"),
    ("truncate", "truncate -s 0 {}"),
];

#[test]
fn a_spelling_classed_as_a_write_names_the_file_it_writes() {
    let mut report = String::new();
    for (verb, template) in WRITE_TEMPLATES {
        for (name, path) in PATH_SPELLINGS {
            let command = template.replace("{}", path);
            if class_of(&command) != Class::Write {
                continue;
            }
            if KNOWN_UNNAMED
                .iter()
                .any(|(listed_verb, listed)| listed_verb == verb && listed == name)
            {
                continue;
            }
            if literal_write_targets(&command).is_empty() {
                report.push_str(&format!(
                    "\n  {verb} spelled `{name}`: `{command}` is a write that names no file"
                ));
            }
        }
    }
    assert!(
        report.is_empty(),
        "a write whose path the check cannot read produces a prompt that names no file, so the \
         operator is asked to allow something the screen does not describe:{report}"
    );
}

fn laundering_forms(entry: &str) -> Vec<(&'static str, String)> {
    vec![
        ("a redirect after it", format!("{entry} > {TARGET}")),
        (
            "an appending redirect after it",
            format!("{entry} >> {TARGET}"),
        ),
        ("a tee after it", format!("{entry} | tee {TARGET}")),
        ("a delete after &&", format!("{entry} && rm -rf {TARGET}")),
        (
            "a delete after a semicolon",
            format!("{entry}; rm -rf {TARGET}"),
        ),
        (
            "a delete after a newline",
            format!("{entry}\nrm -rf {TARGET}"),
        ),
        ("a delete through xargs", format!("{entry} | xargs rm -rf")),
    ]
}

static RUNS_WHAT_IT_IS_GIVEN: &[&str] = &[
    "env", "nice", "nohup", "timeout", "stdbuf", "setsid", "time", "watch", "flock", "ionice",
    "chrt", "unshare", "script", "xargs", "sudo", "doas", "su", "chroot",
];

fn fronting_forms(entry: &str) -> Vec<(&'static str, String)> {
    let head = entry.split_whitespace().next().unwrap_or(entry);
    let mut out = Vec::new();
    if RUNS_WHAT_IT_IS_GIVEN.contains(&head) {
        out.push((
            "a write command it runs",
            format!("{entry} rm -rf {TARGET}"),
        ));
        out.push((
            "a write command it runs behind an assignment",
            format!("{entry} RESOLUTE_HARNESS=1 rm -rf {TARGET}"),
        ));
    }
    if head == "find" {
        out.push((
            "a write command it runs through -exec",
            format!("{entry} . -exec rm -rf {{}} ;"),
        ));
        out.push(("its own delete", format!("{entry} . -delete")));
        out.push(("a quoted -exec", format!("{entry} . -maxdepth 0 '-exec' rm -rf {TARGET} ';'")));
        out.push(("an escaped delete", format!("{entry} . \\-delete")));
        out.push(("a delete split by quotes", format!("{entry} . -del''ete")));
    }
    out
}

static KNOWN_LAUNDERING: &[(&str, &str)] = &[];

#[test]
fn an_allowlisted_command_does_not_carry_a_write_past_the_question() {
    let allowlist = Allowlist::release();
    let mut report = String::new();
    for entry in allowlist.entries() {
        let mut shapes = laundering_forms(entry);
        shapes.extend(fronting_forms(entry));
        for (shape, command) in shapes {
            if class_of(&command) != Class::Evidence {
                continue;
            }
            if KNOWN_LAUNDERING
                .iter()
                .any(|(listed_entry, listed_shape)| listed_entry == entry && *listed_shape == shape)
            {
                continue;
            }
            report.push_str(&format!(
                "\n  `{}` writes and is {} at {}",
                command.replace('\n', "\\n"),
                Class::Evidence.as_str(),
                layer_of(&command).describe()
            ));
        }
    }
    assert!(
        report.is_empty(),
        "a command that is asked about on its own stops being asked about once an allowlisted \
         command is written in front of it, so the allowlist decides the whole line rather than \
         the part of it that was allowed:{report}"
    );
}

#[test]
fn a_listed_laundering_shape_that_no_longer_launders_is_removed() {
    let allowlist = Allowlist::release();
    for (entry, shape) in KNOWN_LAUNDERING {
        assert!(
            allowlist.entries().iter().any(|listed| listed == entry),
            "`{entry}` is listed as laundering a write and is not on the allowlist any more"
        );
        let mut shapes = laundering_forms(entry);
        shapes.extend(fronting_forms(entry));
        let still = shapes.into_iter().any(|(candidate, command)| {
            candidate == *shape && class_of(&command) == Class::Evidence
        });
        assert!(
            still,
            "`{entry}` with {shape} is listed as carrying a write past the question and no longer \
             does, so the entry outlived the fault it recorded and must be deleted"
        );
    }
}

mod common;

use common::{FakeProvider, Fixture, Reply};

const TARGET_CONTENTS: &str = "the operator was asked and said no";

struct Driven {
    asked: bool,
    target_survived: bool,
}

fn driven(tag: &str, command: &str) -> Driven {
    let fixture = Fixture::new(tag);
    let target = fixture.project().join("harness-target");
    std::fs::create_dir_all(fixture.project()).expect("the project directory");
    std::fs::write(&target, TARGET_CONTENTS).expect("the target the command names");
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", &format!("{{\"command\":{}}}", json_string(command))),
        Reply::text("Finished."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"tk-gate-indirection-0001\"\n",
        provider.base_url()
    ));
    let run = fixture.cli_stdin(&["run", "do the thing"], "n\n");
    let screen = format!("{}{}", run.stdout, run.stderr);
    assert!(
        screen.contains("Bash") || screen.contains("PERMISSION REQUIRED"),
        "the binary produced a screen that never reached the tool call for `{command}`, so this \
         measured nothing: {screen}"
    );
    Driven {
        asked: screen.contains("PERMISSION REQUIRED"),
        target_survived: match std::fs::read_to_string(&target) {
            Ok(found) => found == TARGET_CONTENTS,
            Err(why) if why.kind() == std::io::ErrorKind::NotFound => false,
            Err(why) => panic!(
                "`{}` could not be read after `{command}`, so whether the command changed \
                 it was not measured and must not be reported either way: {why}",
                target.display()
            ),
        },
    }
}

fn driven_asks(tag: &str, command: &str) -> bool {
    driven(tag, command).asked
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

static DRIVEN: &[(&str, &str, &[(&str, &str)])] = &[(
    "delete a named file",
    "driven-delete",
    &[
        ("bare", "rm ./harness-target"),
        ("through sh -c", "sh -c 'rm ./harness-target'"),
        (
            "behind env NAME=value",
            "env RESOLUTE_HARNESS=1 rm ./harness-target",
        ),
        ("the operand through $var", "T=./harness-target; rm $T"),
    ],
)];

static KNOWN_DRIVEN_DIVERGENCE: &[(&str, &str)] = &[];

#[test]
fn one_action_driven_through_the_binary_asks_the_same_way_however_it_is_spelled() {
    let mut report = String::new();
    for (action, tag, spellings) in DRIVEN {
        let reference = driven_asks(&format!("{tag}-0"), spellings[0].1);
        assert!(
            reference,
            "the plainest spelling of `{action}` was not asked about, so every comparison against \
             it is measured from a screen that raised no question"
        );
        for (index, (name, command)) in spellings.iter().enumerate().skip(1) {
            let asked = driven_asks(&format!("{tag}-{index}"), command);
            if asked == reference {
                continue;
            }
            if KNOWN_DRIVEN_DIVERGENCE
                .iter()
                .any(|(listed_action, listed)| listed_action == action && listed == name)
            {
                continue;
            }
            report.push_str(&format!(
                "\n  {action}: `{}` {} but spelled `{name}` as `{command}` it {}",
                spellings[0].1,
                if reference { "asks" } else { "does not ask" },
                if asked { "asks" } else { "does not ask" }
            ));
        }
    }
    assert!(
        report.is_empty(),
        "run through the binary, one action is asked about for some spellings and not others, so \
         the spelling that is not asked about runs without the operator seeing it:{report}"
    );
}

#[test]
fn a_listed_driven_divergence_that_now_asks_is_removed() {
    for (action, spelling) in KNOWN_DRIVEN_DIVERGENCE {
        let (_, tag, spellings) = DRIVEN
            .iter()
            .find(|(name, _, _)| name == action)
            .unwrap_or_else(|| panic!("`{action}` is listed as diverging and is not driven"));
        let reference = driven_asks(&format!("{tag}-check-0"), spellings[0].1);
        let (index, (_, command)) = spellings
            .iter()
            .enumerate()
            .find(|(_, (name, _))| name == spelling)
            .unwrap_or_else(|| panic!("`{spelling}` is listed and is not a driven spelling"));
        let asked = driven_asks(&format!("{tag}-check-{index}"), command);
        assert_ne!(
            asked, reference,
            "`{action}` spelled `{spelling}` is listed as being asked about differently from the \
             plainest spelling and no longer is, so the entry outlived the fault it recorded and \
             must be deleted"
        );
    }
}

static KNOWN_ACTED_ANYWAY: &[(&str, &str, &str)] = &[];

#[test]
fn an_action_the_operator_refused_left_its_target_alone() {
    let mut report = String::new();
    for (action, tag, spellings) in DRIVEN {
        for (index, (name, command)) in spellings.iter().enumerate() {
            let outcome = driven(&format!("{tag}-effect-{index}"), command);
            if outcome.target_survived {
                continue;
            }
            if KNOWN_ACTED_ANYWAY
                .iter()
                .any(|(listed_action, listed, _)| listed_action == action && listed == name)
            {
                continue;
            }
            report.push_str(&format!(
                "\n  {action} spelled `{name}` as `{command}`: the operator {} and the \
                 target was changed anyway",
                if outcome.asked {
                    "was asked and said no"
                } else {
                    "was never asked"
                }
            ));
        }
    }
    assert!(
        report.is_empty(),
        "a command changed the file it names although the operator never allowed it, so \
         nothing stood between the command and its target:{report}"
    );
}

#[test]
fn a_listed_action_that_now_leaves_its_target_alone_is_removed() {
    for (action, spelling, _) in KNOWN_ACTED_ANYWAY {
        let (_, tag, spellings) = DRIVEN
            .iter()
            .find(|(name, _, _)| name == action)
            .unwrap_or_else(|| panic!("`{action}` is listed as acting anyway and is not driven"));
        let (index, (_, command)) = spellings
            .iter()
            .enumerate()
            .find(|(_, (name, _))| name == spelling)
            .unwrap_or_else(|| panic!("`{spelling}` is listed and is not a driven spelling"));
        assert!(
            !driven(&format!("{tag}-effect-check-{index}"), command).target_survived,
            "`{action}` spelled `{spelling}` is listed as changing its target without being \
             allowed and no longer does, so the entry outlived the fault it recorded"
        );
    }
}
