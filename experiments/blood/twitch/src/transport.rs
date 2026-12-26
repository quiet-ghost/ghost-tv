//! One bounded HTTPS request with no redirects or proxy. A trait so tests never reach Twitch.

use crate::wire::Code;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(10);
const BODY_LIMIT: u64 = 1 << 20;

/// Carries tokens, so it deliberately has no `Debug`.
pub struct Request {
    pub url: String,
    pub query: Vec<(&'static str, String)>,
    /// A form makes it a POST.
    pub form: Option<Vec<(&'static str, String)>>,
    pub authorization: Option<String>,
    pub client_id: Option<String>,
}

pub trait Transport {
    /// The status and body of any HTTP answer; `Offline` or `Timeout` when there is none.
    fn send(&mut self, request: &Request) -> Result<(u16, String), Code>;
}

pub struct Https {
    agent: ureq::Agent,
}

impl Https {
    pub fn new() -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(TIMEOUT))
            .http_status_as_error(false)
            .https_only(true)
            .max_redirects(0)
            .proxy(None)
            .build()
            .into();
        Self { agent }
    }
}

fn fault(error: ureq::Error) -> Code {
    match error {
        ureq::Error::Timeout(_) => Code::Timeout,
        ureq::Error::BodyExceedsLimit(_) => Code::Invalid,
        _ => Code::Offline,
    }
}

impl Transport for Https {
    fn send(&mut self, request: &Request) -> Result<(u16, String), Code> {
        let response = match &request.form {
            Some(form) => {
                let mut call = self.agent.post(&request.url);
                if let Some(id) = &request.client_id {
                    call = call.header("Client-Id", id);
                }
                if let Some(authorization) = &request.authorization {
                    call = call.header("Authorization", authorization);
                }
                call.send_form(form.iter().map(|(k, v)| (*k, v.as_str())))
            }
            None => {
                let mut call = self
                    .agent
                    .get(&request.url)
                    .query_pairs(request.query.iter().map(|(k, v)| (*k, v.as_str())));
                if let Some(id) = &request.client_id {
                    call = call.header("Client-Id", id);
                }
                if let Some(authorization) = &request.authorization {
                    call = call.header("Authorization", authorization);
                }
                call.call()
            }
        };
        let mut response = response.map_err(fault)?;
        let status = response.status().as_u16();
        let body = response
            .body_mut()
            .with_config()
            .limit(BODY_LIMIT)
            .read_to_string()
            .map_err(fault)?;
        Ok((status, body))
    }
}
