use crate::model::Provider;
use log::warn;

/// Window assumed for a model the table does not know. Small on purpose: a
/// request over the real window fails, while one under it only costs history.
const UNKNOWN_CONTEXT_WINDOW: u64 = 8_192;

/// The tokens a model accepts in one request. The config can override it.
pub fn context_window(provider: &Provider, model: &str, configured: Option<u64>) -> u64 {
    if let Some(window) = configured {
        return window;
    }
    known_context_window(provider, model).unwrap_or_else(|| {
        warn!("unknown context window for model {model}, assuming {UNKNOWN_CONTEXT_WINDOW} tokens; set context_window in the config");
        UNKNOWN_CONTEXT_WINDOW
    })
}

fn known_context_window(provider: &Provider, model: &str) -> Option<u64> {
    let window = match (provider, model) {
        (Provider::OpenAI, "gpt-3.5-turbo") => 16_385,
        (Provider::OpenAI, "gpt-4") => 8_192,
        (Provider::OpenAI, "gpt-4-turbo" | "gpt-4o" | "gpt-4o-mini") => 128_000,
        (Provider::OpenAI, "gpt-4.1" | "gpt-4.1-mini" | "gpt-4.1-nano") => 1_047_576,
        (Provider::Gemini, "gemini-2.0-flash" | "gemini-2.5-flash" | "gemini-2.5-pro") => 1_048_576,
        _ => return None,
    };
    Some(window)
}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn known_models_use_their_window() {
        assert_eq!(
            context_window(&Provider::OpenAI, "gpt-3.5-turbo", None),
            16_385
        );
        assert_eq!(
            context_window(&Provider::Gemini, "gemini-2.5-pro", None),
            1_048_576
        );
    }

    #[test]
    fn the_config_overrides_the_table() {
        assert_eq!(
            context_window(&Provider::OpenAI, "gpt-4o", Some(4_000)),
            4_000
        );
    }

    #[test]
    fn unknown_models_get_the_small_default() {
        assert_eq!(
            context_window(&Provider::OpenAI, "some-new-model", None),
            UNKNOWN_CONTEXT_WINDOW
        );
    }
}
