mod common;

use resolute::agents::{index, lifecycle::{State, Trigger}};
use resolute::storage::{Layout, perms::Policy};

#[test]
fn an_update_returns_each_agent_to_its_service_state() {
    let fixture = common::Fixture::new("update-service-state");
    let layout = Layout::at(fixture.home());
    for (name, before) in [("registered", State::Registered), ("active", State::Active), ("dormant", State::Dormant), ("running", State::Running), ("paused", State::Paused), ("terminated", State::Terminated)] {
        index::install(&layout, name, Policy::default()).unwrap();
        if before != State::Registered {
            index::activate(&layout, name, Policy::default()).unwrap();
            match before {
                State::Running => { index::apply(&layout, name, Trigger::ScheduleFires, Policy::default()).unwrap(); },
                State::Dormant => { index::apply(&layout, name, Trigger::ActivationComplete, Policy::default()).unwrap(); },
                State::Paused => { index::apply(&layout, name, Trigger::Pause, Policy::default()).unwrap(); },
                State::Terminated => { index::apply(&layout, name, Trigger::Terminate, Policy::default()).unwrap(); },
                _ => {}
            }
        }
        index::apply(&layout, name, Trigger::Update, Policy::default()).unwrap();
        let stored = index::row_of(&layout, name).unwrap();
        assert_eq!(stored.state, State::Updating);
        index::apply(&layout, name, Trigger::UpdateSucceeded(before), Policy::default()).unwrap();
        assert_eq!(index::state_of(&layout, name).unwrap(), if before == State::Running { State::Dormant } else { before }, "an update changed {name}'s service state");
    }
}

#[test]
fn run_refuses_an_unrecognized_switch_before_starting_a_session() {
    let fixture = common::Fixture::new("run-switch");
    let run = fixture.cli(&["run", "--daemon", "look"]);
    let said = run.all();
    assert!(!run.ok && said.contains("--daemon") && said.contains("does not take"), "{said}");
}

#[test]
fn an_update_failure_does_not_put_an_unarmed_agent_in_service() {
    let fixture = common::Fixture::new("update-failure-service");
    let layout = Layout::at(fixture.home());
    for before in [State::Registered, State::Terminated, State::Dormant, State::Paused] {
        let name = before.as_str();
        index::install(&layout, name, Policy::default()).unwrap();
        if before != State::Registered {
            index::activate(&layout, name, Policy::default()).unwrap();
            let trigger = match before { State::Terminated => Trigger::Terminate, State::Paused => Trigger::Pause, _ => Trigger::ActivationComplete };
            index::apply(&layout, name, trigger, Policy::default()).unwrap();
        }
        index::apply(&layout, name, Trigger::Update, Policy::default()).unwrap();
        index::apply(&layout, name, Trigger::UpdateFailed(State::Active), Policy::default()).unwrap();
        let expected = if matches!(before, State::Registered | State::Terminated) { before } else { State::Paused };
        assert_eq!(index::state_of(&layout, name).unwrap(), expected);
    }
}
