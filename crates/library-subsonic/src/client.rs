//! Minimal OpenSubsonic REST client: token auth, JSON envelope handling, error mapping.

use md5::{Digest, Md5};
use music_core::{ProviderError, Result};
use rand::RngExt;
use rand::distr::Alphanumeric;
use serde::de::DeserializeOwned;
use serde_json::Value;
use url::Url;

/// Subsonic API version we speak. 1.16.1 is the last version of the original spec,
/// which OpenSubsonic servers extend.
pub const API_VERSION: &str = "1.16.1";

pub type Params = Vec<(&'static str, String)>;

#[derive(Debug, Clone)]
pub struct SubsonicClient {
    http: reqwest::Client,
    base: Url,
    username: String,
    password: String,
    client_name: String,
}

/// Top-level fields every Subsonic response carries.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServerHello {
    pub server_type: Option<String>,
    pub server_version: Option<String>,
    pub open_subsonic: bool,
}

impl SubsonicClient {
    pub fn new(
        http: reqwest::Client,
        base: Url,
        username: String,
        password: String,
        client_name: String,
    ) -> Self {
        Self {
            http,
            base,
            username,
            password,
            client_name,
        }
    }

    /// Auth and format parameters. A fresh salt per call, as the spec recommends.
    fn auth_params(&self) -> Params {
        let salt: String = rand::rng()
            .sample_iter(Alphanumeric)
            .take(12)
            .map(char::from)
            .collect();
        let token = hex::encode(Md5::digest(format!("{}{salt}", self.password).as_bytes()));
        vec![
            ("u", self.username.clone()),
            ("t", token),
            ("s", salt),
            ("v", API_VERSION.to_owned()),
            ("c", self.client_name.clone()),
            ("f", "json".to_owned()),
        ]
    }

    /// Full URL for an endpoint including auth, for things fetched by other components
    /// (the audio engine streams, the image loader fetches cover art).
    pub fn signed_url(&self, endpoint: &str, params: &[(&'static str, String)]) -> Result<Url> {
        let mut url = self.endpoint(endpoint)?;
        {
            let mut query = url.query_pairs_mut();
            for (key, value) in self.auth_params().iter().chain(params) {
                query.append_pair(key, value);
            }
        }
        Ok(url)
    }

    fn endpoint(&self, endpoint: &str) -> Result<Url> {
        // `base` may have a path prefix (reverse proxy), so join relative to it.
        let mut base = self.base.clone();
        if !base.path().ends_with('/') {
            let path = format!("{}/", base.path());
            base.set_path(&path);
        }
        base.join(&format!("rest/{endpoint}"))
            .map_err(|e| ProviderError::Other(format!("bad server URL: {e}")))
    }

    /// Call an endpoint and return the whole `subsonic-response` object after checking status.
    pub async fn call_raw(
        &self,
        endpoint: &str,
        params: &[(&'static str, String)],
    ) -> Result<Value> {
        let url = self.endpoint(endpoint)?;
        let mut query = self.auth_params();
        query.extend(params.iter().cloned());

        tracing::debug!(endpoint, "subsonic request");
        let response = self
            .http
            .get(url)
            .query(&query)
            .send()
            .await
            .map_err(network_error)?;

        let status = response.status();
        if status == reqwest::StatusCode::UNAUTHORIZED {
            return Err(ProviderError::Unauthorized);
        }
        if status == reqwest::StatusCode::NOT_FOUND {
            return Err(ProviderError::NotFound);
        }
        if !status.is_success() {
            return Err(ProviderError::Server {
                code: i64::from(status.as_u16()),
                message: status.canonical_reason().unwrap_or("HTTP error").to_owned(),
            });
        }

        let body: Value = response.json().await.map_err(network_error)?;
        unwrap_envelope(body)
    }

    /// Call an endpoint and deserialize the field `key` of the response.
    ///
    /// A missing `key` deserializes from an empty object, since servers omit empty results.
    pub async fn get<T: DeserializeOwned>(
        &self,
        endpoint: &str,
        params: &[(&'static str, String)],
        key: &str,
    ) -> Result<T> {
        let mut response = self.call_raw(endpoint, params).await?;
        let value = response
            .get_mut(key)
            .map(Value::take)
            .unwrap_or_else(|| Value::Object(Default::default()));
        serde_json::from_value(value)
            .map_err(|e| ProviderError::Decode(format!("{endpoint}.{key}: {e}")))
    }

    /// Call an endpoint that only returns status.
    pub async fn call(&self, endpoint: &str, params: &[(&'static str, String)]) -> Result<()> {
        self.call_raw(endpoint, params).await.map(|_| ())
    }

    pub async fn hello(&self) -> Result<ServerHello> {
        let response = self.call_raw("ping", &[]).await?;
        Ok(ServerHello {
            server_type: response
                .get("type")
                .and_then(Value::as_str)
                .map(str::to_owned),
            server_version: response
                .get("serverVersion")
                .and_then(Value::as_str)
                .map(str::to_owned),
            open_subsonic: response
                .get("openSubsonic")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        })
    }
}

/// Take `subsonic-response`, turning `status: failed` into a [`ProviderError`].
pub fn unwrap_envelope(mut body: Value) -> Result<Value> {
    let response = body
        .get_mut("subsonic-response")
        .map(Value::take)
        .ok_or_else(|| ProviderError::Decode("missing subsonic-response".into()))?;

    match response.get("status").and_then(Value::as_str) {
        Some("ok") => Ok(response),
        _ => {
            let error = response.get("error");
            let code = error
                .and_then(|e| e.get("code"))
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let message = error
                .and_then(|e| e.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("request failed")
                .to_owned();
            Err(map_subsonic_error(code, message))
        }
    }
}

fn map_subsonic_error(code: i64, message: String) -> ProviderError {
    match code {
        // 40: wrong credentials, 41: token auth unsupported, 44: invalid API key.
        40 | 41 | 44 => ProviderError::Unauthorized,
        70 => ProviderError::NotFound,
        _ => ProviderError::Server { code, message },
    }
}

/// Errors name the address they're about. Its query is left out, as it has the username and a
/// token that logs in, and errors end up on the screen and in the log.
pub fn network_error(mut error: reqwest::Error) -> ProviderError {
    if let Some(url) = error.url_mut() {
        url.set_query(None);
    }
    if error.is_decode() {
        ProviderError::Decode(error.to_string())
    } else {
        ProviderError::Network(error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn client(base: &str) -> SubsonicClient {
        SubsonicClient::new(
            reqwest::Client::new(),
            Url::parse(base).unwrap(),
            "alice".into(),
            "sesame".into(),
            "test".into(),
        )
    }

    #[test]
    fn signed_url_has_valid_token() {
        let url = client("https://music.example.com/navidrome")
            .signed_url("stream", &[("id", "42".into())])
            .unwrap();
        assert_eq!(url.path(), "/navidrome/rest/stream");

        let pairs: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
        let expected = hex::encode(Md5::digest(format!("sesame{}", pairs["s"]).as_bytes()));
        assert_eq!(pairs["t"], expected);
        assert_eq!(pairs["u"], "alice");
        assert_eq!(pairs["id"], "42");
        assert_eq!(pairs["s"].len(), 12);
    }

    #[test]
    fn base_without_trailing_slash_keeps_prefix() {
        let url = client("http://localhost:4533")
            .signed_url("ping", &[])
            .unwrap();
        assert_eq!(url.path(), "/rest/ping");
    }

    #[test]
    fn failed_envelope_maps_errors() {
        let body = json!({"subsonic-response": {"status": "failed", "version": "1.16.1",
            "error": {"code": 40, "message": "Wrong username or password"}}});
        assert_eq!(unwrap_envelope(body), Err(ProviderError::Unauthorized));

        let body = json!({"subsonic-response": {"status": "failed",
            "error": {"code": 70, "message": "Album not found"}}});
        assert_eq!(unwrap_envelope(body), Err(ProviderError::NotFound));
    }
}
