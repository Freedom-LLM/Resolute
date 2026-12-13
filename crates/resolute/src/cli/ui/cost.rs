use crate::gateway::usage;

#[derive(Clone, Debug, PartialEq)]
pub enum Display {
    Free,
    Amount(String),
    Unavailable,
}

impl Display {
    pub fn of(adapter: &str, provider: &str, reported: Option<f64>) -> Display {
        Self::from_reported(reported, usage::self_hosted(adapter, provider))
    }

    pub fn from_reported(reported: Option<f64>, self_hosted: bool) -> Display {
        if self_hosted && !reported.is_some_and(|cost| cost > 0.0) {
            return Display::Free;
        }
        match reported {
            Some(cost) => Display::Amount(whole_cents(cost)),
            None => Display::Unavailable,
        }
    }

    pub fn text(&self) -> Option<&str> {
        match self {
            Display::Free => Some("FREE"),
            Display::Amount(text) => Some(text),
            Display::Unavailable => None,
        }
    }
}

fn whole_cents(cost: f64) -> String {
    let micro = (cost.max(0.0) * 1_000_000.0).round() as u64;
    let cents = micro / 10_000;
    format!("${}.{:02}", cents / 100, cents % 100)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_local_model_is_free_and_priced_spend_beside_it_is_still_shown() {
        assert_eq!(super::Display::from_reported(Some(1.25), true).text(), Some("$1.25"));
        assert_eq!(super::Display::from_reported(Some(0.0), true).text(), Some("FREE"));
        assert_eq!(super::Display::from_reported(None, true).text(), Some("FREE"));
    }

    use super::*;

    #[test]
    fn whole_cents_floors_rather_than_rounding() {
        assert_eq!(whole_cents(0.0427), "$0.04");
    }

    #[test]
    fn sub_cent_amounts_never_round_up_to_a_charge_that_did_not_happen() {
        assert_eq!(whole_cents(0.0451), "$0.04");
        assert_eq!(whole_cents(0.009), "$0.00");
    }

    #[test]
    fn an_exact_amount_is_not_shown_a_cent_low() {
        assert_eq!(whole_cents(0.29), "$0.29");
        assert_eq!(whole_cents(0.57), "$0.57");
        assert_eq!(whole_cents(1.15), "$1.15");
    }

    #[test]
    fn larger_amounts_keep_both_decimal_places() {
        assert_eq!(whole_cents(12.5), "$12.50");
        assert_eq!(whole_cents(3.0), "$3.00");
        assert_eq!(whole_cents(107.019), "$107.01");
    }

    #[test]
    fn a_local_backend_shows_free() {
        assert_eq!(Display::of("llama_cpp", "", None), Display::Free);
        assert_eq!(Display::of("openai_compat", "vllm", Some(0.0)), Display::Free);
        assert_eq!(Display::of("llama_cpp", "", None).text(), Some("FREE"));
    }

    #[test]
    fn an_api_backend_shows_the_provider_figure() {
        assert_eq!(
            Display::of("openai_compat", "", Some(0.0427)),
            Display::Amount("$0.04".to_string())
        );
    }

    #[test]
    fn an_api_backend_with_nothing_reported_yet_shows_nothing_not_zero() {
        assert_eq!(Display::of("openai_compat", "", None), Display::Unavailable);
        assert_eq!(Display::of("openai_compat", "", None).text(), None);
    }

    #[test]
    fn a_cost_the_provider_reported_is_shown_whatever_the_backend() {
        assert!(!usage::capabilities("anthropic").supports_per_request_cost);
        assert_eq!(Display::of("anthropic", "", Some(5.0)), Display::Amount("$5.00".to_string()));
        assert_eq!(Display::of("anthropic", "", None), Display::Unavailable);
    }

    #[test]
    fn free_and_unavailable_are_different_answers() {
        assert_ne!(
            Display::of("openai_compat", "", None),
            Display::of("llama_cpp", "", None)
        );
    }

    #[test]
    fn nothing_in_this_module_multiplies_tokens_by_a_rate() {
        let from_provider = Some(0.25);
        assert_eq!(
            Display::of("openai_compat", "", from_provider).text(),
            Some("$0.25")
        );
    }
}
