//! The model adapter: an OpenAI-compatible chat-completions endpoint.
//!
//! `ChatMessage` and the JSON body are this crate's business. The use cases only
//! know a [`Prompt`] and a reply.

use std::path::PathBuf;
use std::time::Duration;

use monkey_app::{Model, ModelError, Prompt, Speaker};
use serde_json::{json, Value};

use crate::config::ModelConfig;

/// A model behind `POST <base_url>/chat/completions`.
pub struct ChatCompletions {
    state_root: PathBuf,
}

impl ChatCompletions {
    pub fn new(state_root: impl Into<PathBuf>) -> ChatCompletions {
        ChatCompletions {
            state_root: state_root.into(),
        }
    }
}

impl Model for ChatCompletions {
    fn reply(&self, prompt: &Prompt) -> Result<String, ModelError> {
        let config = ModelConfig::load(&self.state_root)?;
        let key = config.read_key().map_err(ModelError::from)?;

        let mut messages = vec![json!({ "role": "system", "content": prompt.system })];
        for line in &prompt.history {
            let role = match line.speaker {
                Speaker::Person => "user",
                Speaker::Captain => "assistant",
            };
            messages.push(json!({ "role": role, "content": line.text }));
        }
        let body = json!({ "model": config.model, "messages": messages });

        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(10))
            .timeout(Duration::from_secs(180))
            .build();
        let response = agent
            .post(&config.chat_url())
            .set("content-type", "application/json")
            .set("authorization", &format!("Bearer {key}"))
            .send_string(&body.to_string());

        let response = match response {
            Ok(response) => response,
            Err(ureq::Error::Status(status, response)) => {
                let message = response.into_string().unwrap_or_default();
                let message = message.trim();
                return Err(ModelError::Refused {
                    status,
                    message: if message.is_empty() {
                        "no reason given".to_string()
                    } else {
                        message.chars().take(400).collect()
                    },
                });
            }
            Err(ureq::Error::Transport(error)) => {
                return Err(ModelError::Unreachable(error.to_string()));
            }
        };

        let text = response
            .into_string()
            .map_err(|error| ModelError::Unreachable(format!("could not read the answer: {error}")))?;
        let value: Value = serde_json::from_str(&text).map_err(|error| {
            ModelError::Unreachable(format!("the answer was not JSON: {error}"))
        })?;
        value["choices"][0]["message"]["content"]
            .as_str()
            .map(str::to_string)
            .filter(|reply| !reply.trim().is_empty())
            .ok_or(ModelError::Empty)
    }
}
