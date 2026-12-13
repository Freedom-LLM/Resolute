mod common;

use common::{FakeProvider, Fixture};
use resolute::daemon::{perm::Broker, protocol::{ServerMessage, View}, registry::{Registry, Sink}};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Frames(Mutex<Vec<ServerMessage>>);

impl Sink for Frames {
    fn send(&self, message: &ServerMessage) {
        self.0.lock().unwrap().push(message.clone());
    }

    fn device(&self) -> Option<String> {
        None
    }

    fn asks_a_person(&self) -> bool {
        true
    }
}

#[test]
fn a_kill_announces_one_ending_to_an_attached_client() {
    for force in [false, true] {
        let provider = FakeProvider::start(vec![]);
        let fixture = Fixture::new(if force { "kill-forced-frames" } else { "kill-graceful-frames" });
        fixture.write_config(&format!(
            "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:{}/v1\"\n", provider.port
        ));
        let registry = Registry::new(fixture.home(), Broker::new());
        let sink = Arc::new(Frames::default());
        let id = registry.start(fixture.project().to_str().unwrap(),
            Some((View::Rendered, sink.clone(), 80, 24)), None).expect("attached session");
        registry.kill(&id, force).expect("kill settles");
        let frames = sink.0.lock().unwrap();
        let ending: Vec<_> = frames.iter().enumerate().filter(|(_, frame)|
            matches!(frame, ServerMessage::State { session_id, state } if session_id == &id && state == "killed")
        ).collect();
        assert_eq!(ending.len(), 1, "one kill must announce exactly one state frame: {frames:?}");
        let closed: Vec<_> = frames.iter().enumerate().filter(|(_, frame)|
            matches!(frame, ServerMessage::Closed { session_id, state, .. } if session_id == &id && state == "killed")
        ).collect();
        assert_eq!(closed.len(), 1, "one closed frame: {frames:?}");
        assert!(ending[0].0 < closed[0].0, "state is announced before closure");
        assert!(provider.requests().is_empty(), "an idle session must not call a provider");
    }
}
