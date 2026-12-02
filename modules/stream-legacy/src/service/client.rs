//! Typed calls to the owner listener of this device's service, authenticated with the per-start secret from
//! `service.json`. Every body is a contract type generated from the service's Zod schemas.

use std::io::{BufRead, BufReader};
use std::time::Duration;

use serde::de::DeserializeOwned;
use stream_contract::{
    FailureBody, HostRemoteStart, HostRemoteStatus, HostSignInStatus, HostSignOut, LedgerFailure,
    ServiceRegistration,
};

/// Why a call did not produce its value. Messages are written for the person using the app.
#[derive(Clone, Debug)]
pub enum ServiceError {
    /// Nothing answered: the service is stopped, still starting, or another program holds its port.
    Unreachable(String),
    /// The service answered with an explained failure.
    Refused(LedgerFailure),
    /// The response did not match the contract, usually a client and service from different builds.
    Protocol(String),
    /// Something on this device failed before anything was sent, such as reading a chosen file.
    Local(String),
}

/// Reads a call's JSON result as its contract type; a mismatch is a protocol failure.
pub fn parse<T: serde::de::DeserializeOwned>(
    result: Result<serde_json::Value, ServiceError>,
) -> Result<T, ServiceError> {
    result.and_then(|value| {
        serde_json::from_value(value).map_err(|error| ServiceError::Protocol(error.to_string()))
    })
}

impl ServiceError {
    pub fn message(&self) -> String {
        match self {
            Self::Unreachable(detail) => format!(
                "The ghost-stream service is not answering ({detail}). It may still be starting; ghost-stream retries automatically."
            ),
            Self::Refused(failure) => failure.message.clone(),
            Self::Local(message) => message.clone(),
            Self::Protocol(detail) => format!(
                "The ghost-stream service sent a response this app does not understand ({detail}). Update the app and the service together."
            ),
        }
    }
}

#[derive(Clone)]
pub struct ServiceClient {
    origin: String,
    authorization: String,
    agent: ureq::Agent,
    stream_agent: ureq::Agent,
}

enum Body<'a> {
    None,
    Json(&'a serde_json::Value),
}

/// A file to upload: the name the service records, and its exact bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UploadFile {
    pub name: String,
    pub bytes: Vec<u8>,
}

/// A `multipart/form-data` body. Field names are fixed by the caller; the file name has quotes and line breaks
/// replaced so it cannot break out of its header.
fn multipart(boundary: &str, fields: &[(String, String)], file: &UploadFile) -> Vec<u8> {
    let mut body = Vec::with_capacity(file.bytes.len() + 512);
    for (name, value) in fields {
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
            )
            .as_bytes(),
        );
    }
    let filename: String = file
        .name
        .chars()
        .map(|c| {
            if matches!(c, '"' | '\r' | '\n' | '\\') {
                '_'
            } else {
                c
            }
        })
        .collect();
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\nContent-Type: text/csv\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(&file.bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}

/// HTTP methods the service's API uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Put,
    Delete,
}

impl ServiceClient {
    pub fn new(registration: &ServiceRegistration) -> Self {
        Self::with_session(registration.origin.clone(), &registration.secret)
    }

    /// A client for any ghost-stream API: this device's owner listener, or a paired host's remote listener.
    pub fn with_session(origin: String, secret: &str) -> Self {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(3)))
            .timeout_global(Some(Duration::from_secs(20)))
            .build()
            .into();
        // The event stream stays open; heartbeats arrive every 20 s, so a silent minute means it is gone.
        let stream_agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(3)))
            .timeout_per_read(Some(Duration::from_secs(60)))
            .build()
            .into();
        Self {
            origin,
            authorization: format!("Bearer {secret}"),
            agent,
            stream_agent,
        }
    }

    pub fn origin(&self) -> &str {
        &self.origin
    }

    fn call<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Body<'_>,
    ) -> Result<T, ServiceError> {
        let url = format!("{}{path}", self.origin);
        let auth = self.authorization.as_str();
        let sent = match (method, body) {
            (Method::Post, Body::Json(json)) => self
                .agent
                .post(&url)
                .header("Authorization", auth)
                .send_json(json),
            (Method::Post, Body::None) => self
                .agent
                .post(&url)
                .header("Authorization", auth)
                .send_empty(),
            (Method::Put, Body::Json(json)) => self
                .agent
                .put(&url)
                .header("Authorization", auth)
                .send_json(json),
            (Method::Put, Body::None) => self
                .agent
                .put(&url)
                .header("Authorization", auth)
                .send_empty(),
            (Method::Delete, Body::Json(json)) => self
                .agent
                .delete(&url)
                .header("Authorization", auth)
                .force_send_body()
                .send_json(json),
            (Method::Delete, Body::None) => {
                self.agent.delete(&url).header("Authorization", auth).call()
            }
            (Method::Get, _) => self.agent.get(&url).header("Authorization", auth).call(),
        };
        let mut response = sent.map_err(|error| ServiceError::Unreachable(error.to_string()))?;
        if response.status().is_success() {
            return response
                .body_mut()
                .read_json::<T>()
                .map_err(|error| ServiceError::Protocol(error.to_string()));
        }
        let status = response.status();
        match response.body_mut().read_json::<FailureBody>() {
            Ok(failure) => Err(ServiceError::Refused(failure.error)),
            Err(_) => Err(ServiceError::Protocol(format!(
                "HTTP {status} without an explanation"
            ))),
        }
    }

    pub fn sign_in_status(&self) -> Result<HostSignInStatus, ServiceError> {
        self.call(Method::Get, "/api/host/sign-in", Body::None)
    }

    pub fn start_sign_in(&self) -> Result<HostSignInStatus, ServiceError> {
        self.call(Method::Post, "/api/host/sign-in", Body::None)
    }

    /// Logs the owner out: the service forgets and revokes their Twitch tokens.
    pub fn sign_out(&self) -> Result<HostSignOut, ServiceError> {
        self.call(Method::Delete, "/api/host/sign-in", Body::None)
    }

    pub fn remote_status(&self) -> Result<HostRemoteStatus, ServiceError> {
        self.call(Method::Get, "/api/host/remote", Body::None)
    }

    pub fn start_hosting(&self, accept_notice: bool) -> Result<HostRemoteStatus, ServiceError> {
        let body = serde_json::to_value(HostRemoteStart { accept_notice })
            .map_err(|error| ServiceError::Protocol(error.to_string()))?;
        self.call(Method::Post, "/api/host/remote", Body::Json(&body))
    }

    pub fn stop_hosting(&self) -> Result<HostRemoteStatus, ServiceError> {
        self.call(Method::Delete, "/api/host/remote", Body::None)
    }

    /// Asks the service to stop. It answers before closing its listeners.
    pub fn shutdown(&self) -> Result<(), ServiceError> {
        self.call::<serde_json::Value>(Method::Post, "/api/host/shutdown", Body::None)
            .map(|_| ())
    }

    /// Posts text fields and one file as `multipart/form-data` (CSV imports). The file's bytes are sent unchanged.
    pub fn upload_value(
        &self,
        path: &str,
        fields: &[(String, String)],
        file: &UploadFile,
    ) -> Result<serde_json::Value, ServiceError> {
        let boundary = format!("ghost-stream-{}", uuid::Uuid::new_v4().simple());
        let body = multipart(&boundary, fields, file);
        let sent = self
            .agent
            .post(format!("{}{path}", self.origin))
            .config()
            // A 20 MiB export over a tunnel takes longer than an ordinary call.
            .timeout_global(Some(Duration::from_secs(180)))
            .build()
            .header("Authorization", self.authorization.as_str())
            .header(
                "Content-Type",
                format!("multipart/form-data; boundary={boundary}"),
            )
            .send(&body[..]);
        let mut response = sent.map_err(|error| ServiceError::Unreachable(error.to_string()))?;
        if response.status().is_success() {
            return response
                .body_mut()
                .read_json()
                .map_err(|error| ServiceError::Protocol(error.to_string()));
        }
        let status = response.status();
        match response.body_mut().read_json::<FailureBody>() {
            Ok(failure) => Err(ServiceError::Refused(failure.error)),
            Err(_) => Err(ServiceError::Protocol(format!(
                "HTTP {status} without an explanation"
            ))),
        }
    }

    /// Any JSON endpoint; the caller parses the value into its contract type.
    pub fn call_value(
        &self,
        method: Method,
        path: &str,
        body: Option<&serde_json::Value>,
    ) -> Result<serde_json::Value, ServiceError> {
        self.call(method, path, body.map_or(Body::None, Body::Json))
    }

    /// Opens `/api/events`; the caller reads it line by line until it ends.
    pub fn open_events(&self) -> Result<Box<dyn BufRead + Send>, ServiceError> {
        self.open_stream("/api/events")
    }

    /// Opens a server-sent event stream (`/api/events`, `/api/chat/events`).
    pub fn open_stream(&self, path: &str) -> Result<Box<dyn BufRead + Send>, ServiceError> {
        let mut response = self
            .stream_agent
            .get(&format!("{}{path}", self.origin))
            .header("Authorization", self.authorization.as_str())
            .header("Accept", "text/event-stream")
            .call()
            .map_err(|error| ServiceError::Unreachable(error.to_string()))?;
        if !response.status().is_success() {
            return Err(match response.body_mut().read_json::<FailureBody>() {
                Ok(failure) => ServiceError::Refused(failure.error),
                Err(_) => ServiceError::Protocol(format!(
                    "HTTP {} for the event stream",
                    response.status()
                )),
            });
        }
        Ok(Box::new(BufReader::new(response.into_body().into_reader())))
    }
}
