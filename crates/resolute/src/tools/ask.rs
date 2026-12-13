use serde_json::{Map, Value, json};

use crate::cli::ui::screen::Bounded;

pub type Answer = Result<Map<String, Value>, String>;

pub(crate) fn question_in_chat(args: &Map<String, Value>) -> Result<String, String> {
    let question = args.get("question").and_then(Value::as_str).ok_or("AskUser: `question` is required.")?;
    let choices: Vec<&str> = args.get("choices").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
    if choices.len() > 4 { return Err("AskUser: at most 4 choices are allowed.".into()); }
    if choices.is_empty() && args.get("allow_free_text").and_then(Value::as_bool) == Some(false) { return Err("AskUser: there is no way to answer this question.".into()); }
    let mut lines = vec![question.to_string()];
    for (index, choice) in choices.iter().enumerate() { lines.push(format!("{}. {choice}", index + 1)); }
    lines.push("Reply in this chat to continue.".to_string());
    Ok(lines.join("\n"))
}

pub fn run<T: crate::cli::ui::screen::Io>(
    screen: &mut crate::cli::ui::screen::Screen<T>,
    args: &Map<String, Value>,
    route: Option<&dyn crate::mcp::elicitation::Route>,
    asker: Option<&'static str>,
) -> std::io::Result<(Answer, Vec<crate::mcp::elicitation::Settled>)> {
    let mut settled = Vec::new();
    let answer = screen.speaking_for(asker, |screen| run_inner(screen, args, route, &mut settled))?;
    Ok((answer, settled))
}

fn run_inner<T: crate::cli::ui::screen::Io>(
    screen: &mut crate::cli::ui::screen::Screen<T>,
    args: &Map<String, Value>,
    route: Option<&dyn crate::mcp::elicitation::Route>,
    settled: &mut Vec<crate::mcp::elicitation::Settled>,
) -> std::io::Result<Answer> {
    let Some(question) = args.get("question").and_then(Value::as_str) else {
        return Ok(Err("AskUser: `question` is required.".into()));
    };

    let choices: Vec<String> = args
        .get("choices")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();

    if choices.len() > 4 {
        return Ok(Err(format!(
            "AskUser: {} choices given; at most 4 are allowed.",
            choices.len()
        )));
    }

    let allow_free_text = args
        .get("allow_free_text")
        .and_then(Value::as_bool)
        .unwrap_or(true);

    if choices.is_empty() && !allow_free_text {
        return Ok(Err(
            "AskUser: with no `choices` and `allow_free_text` false there is no way to answer."
                .into(),
        ));
    }

    let mut lapsed = None;
    if route.is_some() && !screen.has_operator() {
        match elsewhere(question, &choices, allow_free_text, route, settled) {
            Err(why) if why == NOT_ANSWERED_IN_TIME || why == NOBODY_TO_ASK => lapsed = Some(why),
            answered => return Ok(answered),
        }
    }
    let route = if lapsed.is_some() { None } else { route };
    let nobody_answered_here = |settled: &mut Vec<crate::mcp::elicitation::Settled>| match &lapsed {
        Some(why) => Err(why.clone()),
        None => elsewhere(question, &choices, allow_free_text, route, settled),
    };

    if choices.is_empty() {
        return Ok(match screen.ask_line_within(question, no_deadline())? {
            Bounded::Line(response) => Ok(free_text(&response)),
            Bounded::Closed => nobody_answered_here(settled),
            _ if screen.answer_time_ran_out() => Err(TURN_RAN_OUT.into()),
            _ => Err(CANCELED.into()),
        });
    }

    let mut options: Vec<String> = choices.clone();
    if allow_free_text {
        options.push("Something else (type it)".to_string());
    }

    let Some(picked) = screen.ask_choice(question, &options)? else {
        return Ok(if screen.answer_time_ran_out() {
            Err(TURN_RAN_OUT.into())
        } else if screen.input_closed() {
            nobody_answered_here(settled)
        } else {
            Err(CANCELED.into())
        });
    };

    if picked < choices.len() {
        return Ok(Ok(choice(&choices[picked])));
    }

    Ok(match screen.ask_line("Your answer", None, false)? {
        Some(response) => Ok(free_text(&response)),
        None if screen.answer_time_ran_out() => Err(TURN_RAN_OUT.into()),
        None => Err(CANCELED.into()),
    })
}

const TURN_RAN_OUT: &str = "AskUser: the question was not answered within the minutes `limits.question_timeout_minutes` lets a question wait, so it was set aside unanswered; proceed with your best judgment and say what you assumed.";

fn no_deadline() -> std::time::Duration {
    std::time::Duration::from_secs(u32::MAX as u64)
}

fn elsewhere(
    question: &str,
    choices: &[String],
    allow_free_text: bool,
    route: Option<&dyn crate::mcp::elicitation::Route>,
    settled: &mut Vec<crate::mcp::elicitation::Settled>,
) -> Answer {
    use crate::mcp::elicitation::{Direction, Outcome, Settled};

    let Some(route) = route else {
        return Err(NOBODY_TO_ASK.into());
    };
    let schema = if choices.is_empty() || allow_free_text {
        json!({"type": "object", "properties": {"answer": {"type": "string"}}})
    } else {
        json!({
            "type": "object",
            "properties": {"answer": {"type": "string", "enum": choices}},
        })
    };
    let started = std::time::Instant::now();
    let (outcome, content) = route.elicit_remote(question, &schema);
    settled.push(Settled {
        direction: Direction::Outbound,
        peer: CONNECTED_CLIENT.to_string(),
        message: question.to_string(),
        outcome,
        duration_ms: started.elapsed().as_millis() as u64,
    });
    match outcome {
        Outcome::Answered => {
            let text = content
                .get("answer")
                .and_then(Value::as_str)
                .or_else(|| {
                    content
                        .as_object()
                        .and_then(|map| map.values().find_map(Value::as_str))
                })
                .unwrap_or_default()
                .to_string();
            if text.is_empty() {
                return Err(CANCELED.into());
            }
            match choices.iter().find(|offered| **offered == text) {
                Some(offered) => Ok(choice(offered)),
                None => Ok(free_text(&text)),
            }
        }
        Outcome::Declined => Err(CANCELED.into()),
        Outcome::TimedOut => Err(NOT_ANSWERED_IN_TIME.into()),
        Outcome::NoRecipient => Err(NOBODY_TO_ASK.into()),
    }
}

const CONNECTED_CLIENT: &str = "connected-client";

const CANCELED: &str = "AskUser: the operator declined to answer. Do not ask again; proceed with your best \
     judgment and say what you assumed.";

const NOBODY_TO_ASK: &str = "AskUser: nobody is here to answer - this session has no operator at a terminal and \
     no connected client that takes questions, so the question was not put to anyone; proceed with your best \
     judgment and say what you assumed, so the operator can correct it later.";

const NOT_ANSWERED_IN_TIME: &str = "AskUser: the question was put to the connected client and was not answered in \
     time; proceed with your best judgment and say what you assumed.";

fn choice(response: &str) -> Map<String, Value> {
    let mut out = Map::new();
    out.insert("response".into(), json!(response));
    out.insert("response_type".into(), json!("choice"));
    out
}

fn free_text(response: &str) -> Map<String, Value> {
    let mut out = Map::new();
    out.insert("response".into(), json!(response));
    out.insert("response_type".into(), json!("free_text"));
    out
}

#[cfg(test)]
mod tests {
    fn run_answer<T: crate::cli::ui::screen::Io>(
        screen: &mut crate::cli::ui::screen::Screen<T>,
        args: &Map<String, Value>,
    ) -> std::io::Result<Answer> {
        let (answer, settled) = super::run(screen, args, None, None)?;
        assert!(
            settled.is_empty(),
            "a terminal prompt settled an elicitation: {settled:?}"
        );
        Ok(answer)
    }
    use super::*;
    use crate::cli::ui::screen::tests_support::scripted;

    fn args(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn a_question_whose_window_ran_out_says_so_and_not_that_the_operator_declined() {
        use crate::cli::ui::screen::tests_support::{Silent, over};
        for asked in [
            json!({"question": "Which backend?"}),
            json!({"question": "Which backend?", "choices": ["sqlite", "postgres"]}),
        ] {
            let mut screen = over(Silent { keyboard: true });
            screen.question_window = Some(std::time::Duration::from_millis(300));
            let why = run_answer(&mut screen, &args(asked.clone())).unwrap().expect_err("an unanswered question was answered");
            assert_eq!(why, TURN_RAN_OUT, "{asked}");
        }
    }

    #[test]
    fn a_choice_comes_back_typed_as_a_choice() {
        let mut screen = scripted("2\r");
        let answer = run_answer(
            &mut screen,
            &args(json!({
                "question": "Which backend?",
                "choices": ["sqlite", "postgres"],
                "allow_free_text": false
            })),
        )
        .unwrap()
        .unwrap();
        assert_eq!(answer["response"], "postgres");
        assert_eq!(answer["response_type"], "choice");
    }

    #[test]
    fn a_letter_typed_at_the_numbered_list_is_not_taken_as_declining() {
        let mut screen = scripted("a\r1\r");
        let answer = run_answer(
            &mut screen,
            &args(json!({"question": "pick one", "choices": ["a", "b"]})),
        )
        .unwrap();
        let said = String::from_utf8_lossy(&screen.io().out).to_string();
        assert_eq!(
            answer.as_ref().map(|a| a["response"].clone()),
            Ok(json!("a")),
            "a letter typed where a number was asked for ended the question as declined: {said}"
        );
        assert!(said.contains("Not one of the numbers listed"), "the operator was not told to type a number: {said}");
        assert!(
            said.contains("1. a") && said.contains("3. Something else") && !said.contains("1. 1."),
            "the choices are not numbered once each: {said}"
        );
    }

    #[test]
    fn free_text_is_read_when_no_choices_are_offered() {
        let mut screen = scripted("use postgres\r");
        let answer = run_answer(
            &mut screen,
            &args(json!({
                "question": "Which backend?",
                "allow_free_text": true
            })),
        )
        .unwrap()
        .unwrap();
        assert_eq!(answer["response"], "use postgres");
        assert_eq!(answer["response_type"], "free_text");
    }

    #[test]
    fn the_extra_row_lets_the_operator_answer_off_menu() {
        let mut screen = scripted("4\rmariadb\r");
        let answer = run_answer(
            &mut screen,
            &args(json!({
                "question": "Which backend?",
                "choices": ["sqlite", "postgres", "mysql"],
                "allow_free_text": true
            })),
        )
        .unwrap()
        .unwrap();
        assert_eq!(answer["response"], "mariadb");
        assert_eq!(answer["response_type"], "free_text");
    }

    #[test]
    fn more_than_four_choices_is_refused_not_truncated() {
        let mut screen = scripted("1\r");
        let err = run_answer(
            &mut screen,
            &args(json!({
                "question": "?",
                "choices": ["a", "b", "c", "d", "e"]
            })),
        )
        .unwrap()
        .unwrap_err();
        assert!(err.contains("at most 4"), "{err}");
    }

    #[test]
    fn a_question_with_no_way_to_answer_is_refused() {
        let mut screen = scripted("");
        let err = run_answer(
            &mut screen,
            &args(json!({
                "question": "?",
                "allow_free_text": false
            })),
        )
        .unwrap()
        .unwrap_err();
        assert!(err.contains("no way to answer"), "{err}");
    }

    struct Remote {
        outcome: crate::mcp::elicitation::Outcome,
        answer: Value,
        schemas: std::sync::Mutex<Vec<Value>>,
    }

    impl crate::mcp::elicitation::Route for Remote {
        fn elicit_remote(&self, _message: &str, schema: &Value) -> (crate::mcp::elicitation::Outcome, Value) {
            self.schemas.lock().unwrap().push(schema.clone());
            (self.outcome, self.answer.clone())
        }
    }

    fn remote(outcome: crate::mcp::elicitation::Outcome, answer: Value) -> Remote {
        Remote { outcome, answer, schemas: std::sync::Mutex::new(Vec::new()) }
    }

    #[test]
    fn nobody_there_and_no_answer_in_time_are_not_reported_as_the_operator_declining() {
        use crate::mcp::elicitation::Outcome;
        let mut settled = Vec::new();
        let nobody = elsewhere("?", &[], true, None, &mut settled).unwrap_err();
        assert!(nobody.contains("nobody is here") && !nobody.contains("declined"), "{nobody}");
        let absent = remote(Outcome::NoRecipient, json!({}));
        let unrouted = elsewhere("?", &[], true, Some(&absent), &mut settled).unwrap_err();
        assert!(!unrouted.contains("declined"), "{unrouted}");
        let slow = remote(Outcome::TimedOut, json!({}));
        let late = elsewhere("?", &[], true, Some(&slow), &mut settled).unwrap_err();
        assert!(late.contains("not answered in time") && !late.contains("declined"), "{late}");
        let refusing = remote(Outcome::Declined, json!({}));
        let declined = elsewhere("?", &[], true, Some(&refusing), &mut settled).unwrap_err();
        assert!(declined.contains("declined"), "the control: a real refusal is still a refusal: {declined}");
    }

    #[test]
    fn a_remote_question_that_allows_free_text_does_not_limit_the_answer_to_the_choices() {
        use crate::mcp::elicitation::Outcome;
        let mut settled = Vec::new();
        let choices = vec!["sqlite".to_string(), "postgres".to_string()];
        let open = remote(Outcome::Answered, json!({"answer": "duckdb"}));
        let answer = elsewhere("which?", &choices, true, Some(&open), &mut settled).unwrap();
        assert!(open.schemas.lock().unwrap()[0]["properties"]["answer"].get("enum").is_none());
        assert_eq!((answer["response"].as_str(), answer["response_type"].as_str()), (Some("duckdb"), Some("free_text")));
        let closed = remote(Outcome::Answered, json!({"answer": "postgres"}));
        let picked = elsewhere("which?", &choices, false, Some(&closed), &mut settled).unwrap();
        assert!(closed.schemas.lock().unwrap()[0]["properties"]["answer"].get("enum").is_some(), "the control");
        assert_eq!(picked["response_type"], "choice");
    }

    struct NobodyAttachedYet(crate::cli::ui::screen::tests_support::Keys);

    impl crate::cli::ui::screen::Io for NobodyAttachedYet {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> { self.0.read(buf) }
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<()> { self.0.write(bytes) }
        fn flush(&mut self) -> std::io::Result<()> { self.0.flush() }
        fn size(&self) -> crate::cli::ui::term::Size { self.0.size() }
        fn poll(&mut self, timeout_ms: u64) -> bool { self.0.poll(timeout_ms) }
        fn tty(&self) -> crate::cli::ui::term::Tty { self.0.tty() }
        fn has_operator(&self) -> bool { false }
    }

    #[test]
    fn a_question_a_connected_client_let_lapse_stays_open_for_the_sessions_windows() {
        use crate::cli::ui::screen::tests_support::{Keys, over};
        use crate::mcp::elicitation::Outcome;
        for lapsed in [Outcome::TimedOut, Outcome::NoRecipient] {
            let mut screen = over(NobodyAttachedYet(Keys::of(b"use postgres\r")));
            let client = remote(lapsed, json!({}));
            let (answer, settled) = run(&mut screen, &args(json!({"question": "Which backend?"})), Some(&client), None).unwrap();
            assert_eq!(settled.len(), 1, "{lapsed:?}: the connected client was not asked first");
            assert_eq!(
                answer.as_ref().map(|answer| answer["response"].clone()),
                Ok(json!("use postgres")),
                "{lapsed:?}: a question one client let lapse was closed instead of waiting for another window"
            );
        }
    }

    #[test]
    fn control_a_lapsed_question_with_no_window_left_says_why_it_lapsed() {
        use crate::cli::ui::screen::tests_support::{Keys, over};
        use crate::mcp::elicitation::Outcome;
        let mut screen = over(NobodyAttachedYet(Keys::of(b"")));
        let client = remote(Outcome::TimedOut, json!({}));
        let (answer, _) = run(&mut screen, &args(json!({"question": "Which backend?"})), Some(&client), None).unwrap();
        assert_eq!(answer, Err(NOT_ANSWERED_IN_TIME.to_string()));
    }

    #[test]
    fn declining_tells_the_model_to_proceed_rather_than_re_ask() {
        let mut screen = scripted("\x03");
        let err = run_answer(&mut screen, &args(json!({"question": "?"})))
            .unwrap()
            .unwrap_err();
        assert!(err.contains("Do not ask again"), "{err}");
    }
}
