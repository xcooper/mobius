use anyhow::{anyhow, Result};
use rig::completion::{CompletionRequest, Message};
use rig::operation::Completion;
use rig::DynModel;

/// Sends the prompt after the history and returns the model's text reply.
pub async fn reply(
    model: &DynModel<Completion>,
    temperature: f64,
    system_prompt: &str,
    history: &[Message],
    prompt: &str,
) -> Result<String> {
    if prompt.is_empty() {
        return Err(anyhow!("the prompt is empty"));
    }
    // The prompt is the last message of the new request; the history goes before it.
    let mut request = CompletionRequest::new(Message::user(prompt))
        .preamble(system_prompt)
        .temperature(temperature);
    request.chat_history.splice(0..0, history.iter().cloned());
    let response = model.call(request).await?;
    Ok(response.text())
}

#[cfg(test)]
mod test {
    use super::*;
    use rig::completion::message::UserContent;
    use rig::test_utils::{MockCompletionModel, MockTurn};

    #[tokio::test]
    async fn the_model_gets_the_system_prompt_then_the_prompt() {
        let mock = MockCompletionModel::text("answer");
        let model: DynModel<Completion> = mock.clone().into();
        let text = reply(&model, 0.5, "be brief", &[], "hi").await.unwrap();
        assert_eq!(text, "answer");

        let request = mock.requests().pop().unwrap();
        assert_eq!(request.temperature, Some(0.5));
        assert!(matches!(
            &request.chat_history[0],
            Message::System { content } if content == "be brief"
        ));
        let Some(Message::User { content }) = request.chat_history.last() else {
            panic!("no user prompt last: {:?}", request.chat_history);
        };
        assert!(matches!(
            content.first(),
            Some(UserContent::Text(text)) if text.text() == "hi"
        ));
    }

    #[tokio::test]
    async fn an_empty_prompt_never_reaches_the_model() {
        let mock = MockCompletionModel::text("answer");
        let model: DynModel<Completion> = mock.clone().into();
        assert!(reply(&model, 0.0, "be brief", &[], "").await.is_err());
        assert!(mock.requests().is_empty());
    }

    #[tokio::test]
    async fn provider_errors_are_returned() {
        let mock = MockCompletionModel::from_turns([MockTurn::error("no")]);
        let model: DynModel<Completion> = mock.into();
        assert!(reply(&model, 0.0, "be brief", &[], "hi").await.is_err());
    }
}
