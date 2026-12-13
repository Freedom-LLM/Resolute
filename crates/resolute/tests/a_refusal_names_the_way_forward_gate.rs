use resolute::cli::settings::{Ask, Confining, confinement_choice, confinement_stated_or_asked};
use resolute::contribution::Provenance;
use resolute::plugin::install::Confinement;

struct Answers {
    picks: Vec<Option<usize>>,
    said: Vec<String>,
}

impl Answers {
    fn of(picks: Vec<Option<usize>>) -> Answers {
        Answers { picks, said: Vec::new() }
    }
}

impl Ask for Answers {
    fn choice(&mut self, _: &str, options: &[String]) -> std::io::Result<Option<usize>> {
        self.said.push(options.join(" | "));
        Ok(if self.picks.is_empty() {
            None
        } else {
            self.picks.remove(0)
        })
    }
    fn line(&mut self, _: &str, _: Option<&str>, _: bool) -> std::io::Result<Option<String>> {
        Ok(None)
    }
    fn say(&mut self, text: &str) -> std::io::Result<()> {
        self.said.push(text.to_string());
        Ok(())
    }
}

fn package(tag: &str) -> std::path::PathBuf {
    let dir = resolute::storage::scratch::root()
        .join(format!("way-forward-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a package directory");
    std::fs::write(
        dir.join(resolute::contribution::FILE),
        "[plugin]\nname = \"probe\"\nversion = \"1.0.0\"\n\n[command]\nexec = \"/bin/cat\"\n",
    )
    .expect("a manifest");
    dir
}

fn canceled(outcome: Confining) -> String {
    match outcome {
        Confining::Canceled(why) => why,
        Confining::Chosen(_) => panic!("it chose an installation rather than refusing"),
    }
}

const FLAG: &str = "--unconfined";

#[test]
fn a_machine_that_cannot_confine_names_the_flag_that_installs_anyway() {
    let dir = package("stated");
    let mut ask = Answers::of(vec![]);
    let why = canceled(
        confinement_stated_or_asked(
            &mut ask,
            "probe",
            &dir,
            Provenance::OperatorsOwn,
            Some(Confinement::Confined),
            false,
        )
        .expect("the question is asked"),
    );
    assert!(
        why.contains(FLAG),
        "the operator asked for the one thing this machine cannot do and was not told \
         what it can do: {why}"
    );
    assert!(
        !why.contains("after it was offered"),
        "the operator asked for confinement on a machine that never offered it and was told it became unavailable after it was offered: {why}"
    );
    for fact in [
        "is not available on this machine",
        "`resolute doctor` names what is missing",
        "cannot enforce this plugin's declared permissions",
        "Restore user-namespace support and retry",
        "full machine access",
    ] {
        assert!(why.contains(fact), "the refusal omitted `{fact}`: {why}");
    }

    let mut nobody = Answers::of(vec![None]);
    let unanswered = canceled(
        confinement_choice(&mut nobody, "probe", &dir, Provenance::OperatorsOwn, false)
            .expect("the question is asked"),
    );
    assert!(
        unanswered.contains(FLAG),
        "nothing answered the question and the refusal named no way to answer it: \
         {unanswered}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_operator_who_cancels_is_not_argued_with() {
    let dir = package("cancel");
    let mut ask = Answers::of(vec![Some(2)]);
    let why = canceled(
        confinement_choice(&mut ask, "probe", &dir, Provenance::OperatorsOwn, false)
            .expect("the question is asked"),
    );
    assert!(
        !why.contains(FLAG),
        "an operator who asked for nothing to happen is told how to make it happen \
         anyway: {why}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn control_a_machine_that_can_confine_offers_confinement_and_argues_for_nothing() {
    let dir = package("available");
    let mut ask = Answers::of(vec![Some(0)]);
    let outcome = confinement_choice(&mut ask, "probe", &dir, Provenance::OperatorsOwn, true)
        .expect("the question is asked");
    assert!(
        matches!(outcome, Confining::Chosen(Confinement::Confined)),
        "a machine that can confine did not offer it"
    );
    assert!(
        !ask.said.iter().any(|line| line.contains("UNAVAILABLE")),
        "a machine that can confine was told it cannot: {:?}",
        ask.said
    );
    let _ = std::fs::remove_dir_all(&dir);
}
