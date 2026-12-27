//! Navidrome's own REST API (the one its web UI uses).
//!
//! The Subsonic API lacks release-group MBIDs, total counts and most sort orders, which the
//! album browser and the Lidarr matching need. This client logs in with the same credentials,
//! keeps the JWT and refreshes it from response headers, as the Navidrome web UI does.

use std::collections::HashMap;

use music_core::{ProviderError, Result};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use tokio::sync::RwLock;
use url::Url;

use crate::client::network_error;

const AUTH_HEADER: &str = "x-nd-authorization";

#[derive(Debug)]
pub struct NativeClient {
    http: reqwest::Client,
    base: Url,
    username: String,
    password: String,
    session: RwLock<Option<Session>>,
}

#[derive(Debug, Clone)]
struct Session {
    token: String,
    is_admin: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LoginResponse {
    token: String,
    #[serde(default)]
    is_admin: bool,
}

impl NativeClient {
    pub fn new(http: reqwest::Client, base: Url, username: String, password: String) -> Self {
        Self {
            http,
            base,
            username,
            password,
            session: RwLock::new(None),
        }
    }

    fn url(&self, path: &str) -> Result<Url> {
        let mut base = self.base.clone();
        if !base.path().ends_with('/') {
            let path = format!("{}/", base.path());
            base.set_path(&path);
        }
        base.join(path)
            .map_err(|e| ProviderError::Other(format!("bad server URL: {e}")))
    }

    async fn login(&self) -> Result<Session> {
        let response = self
            .http
            .post(self.url("auth/login")?)
            .json(&serde_json::json!({ "username": self.username, "password": self.password }))
            .send()
            .await
            .map_err(network_error)?;

        if response.status() == reqwest::StatusCode::UNAUTHORIZED {
            return Err(ProviderError::Unauthorized);
        }
        if !response.status().is_success() {
            // Not a Navidrome server, or the native API is disabled.
            return Err(ProviderError::Unsupported("Navidrome native API"));
        }
        let login: LoginResponse = response
            .json()
            .await
            .map_err(|e| ProviderError::Decode(e.to_string()))?;
        let session = Session {
            token: login.token,
            is_admin: login.is_admin,
        };
        *self.session.write().await = Some(session.clone());
        Ok(session)
    }

    async fn session(&self) -> Result<Session> {
        if let Some(session) = self.session.read().await.clone() {
            return Ok(session);
        }
        self.login().await
    }

    pub async fn is_admin(&self) -> Result<bool> {
        Ok(self.session().await?.is_admin)
    }

    /// GET a list endpoint (`/api/<resource>`), returning the items and `X-Total-Count`.
    pub async fn list<T: DeserializeOwned>(
        &self,
        resource: &str,
        query: &[(&str, String)],
    ) -> Result<(Vec<T>, Option<u32>)> {
        self.fetch(resource, query).await
    }

    /// GET `/api/<resource>` and deserialize the body, also returning `X-Total-Count`.
    pub async fn fetch<T: DeserializeOwned>(
        &self,
        resource: &str,
        query: &[(&str, String)],
    ) -> Result<(T, Option<u32>)> {
        let response = self
            .send(resource, |http, url| http.get(url).query(query))
            .await?;
        let total = response
            .headers()
            .get("x-total-count")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse().ok());
        let items = response
            .json()
            .await
            .map_err(|e| ProviderError::Decode(format!("native {resource}: {e}")))?;
        Ok((items, total))
    }

    /// PUT a JSON body to `/api/<resource>`, ignoring the response body.
    pub async fn put_json(&self, resource: &str, body: &serde_json::Value) -> Result<()> {
        self.send(resource, |http, url| http.put(url).json(body))
            .await
            .map(drop)
    }

    /// Send a request to `/api/<resource>` with the session token, logging in again once if
    /// the token was rejected. Fails on any unsuccessful status.
    async fn send(
        &self,
        resource: &str,
        build: impl Fn(&reqwest::Client, Url) -> reqwest::RequestBuilder,
    ) -> Result<reqwest::Response> {
        let url = self.url(&format!("api/{resource}"))?;
        let mut retried = false;
        loop {
            let session = self.session().await?;
            tracing::debug!(resource, "navidrome native request");
            let response = build(&self.http, url.clone())
                .header(AUTH_HEADER, format!("Bearer {}", session.token))
                .send()
                .await
                .map_err(network_error)?;

            if response.status() == reqwest::StatusCode::UNAUTHORIZED {
                // Token expired: log in again once.
                *self.session.write().await = None;
                if retried {
                    return Err(ProviderError::Unauthorized);
                }
                retried = true;
                continue;
            }
            let status = response.status();
            if !status.is_success() {
                // Navidrome explains refusals in a short plain-text body.
                let reason = response.text().await.unwrap_or_default();
                let reason = reason.trim();
                return Err(ProviderError::Server {
                    code: i64::from(status.as_u16()),
                    message: if reason.is_empty() || reason.len() > 200 {
                        format!("native API {resource} failed")
                    } else {
                        reason.to_owned()
                    },
                });
            }

            self.refresh_token(&response, session).await;
            return Ok(response);
        }
    }

    /// Navidrome sends a refreshed token on responses; keep it so the session never expires.
    async fn refresh_token(&self, response: &reqwest::Response, session: Session) {
        let Some(fresh) = response
            .headers()
            .get(AUTH_HEADER)
            .and_then(|v| v.to_str().ok())
            .map(|v| v.trim_start_matches("Bearer ").to_owned())
        else {
            return;
        };
        if fresh != session.token {
            *self.session.write().await = Some(Session {
                token: fresh,
                ..session
            });
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct NdParticipant {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct NdGenre {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NdAlbum {
    pub id: String,
    pub name: String,
    pub album_artist: Option<String>,
    pub album_artist_id: Option<String>,
    pub max_year: Option<i32>,
    pub max_original_year: Option<i32>,
    pub song_count: Option<u32>,
    /// Seconds (float).
    pub duration: Option<f64>,
    pub genre: Option<String>,
    pub genres: Option<Vec<NdGenre>>,
    pub mbz_album_id: Option<String>,
    pub mbz_release_group_id: Option<String>,
    pub mbz_album_artist_id: Option<String>,
    /// e.g. "album", "album;compilation" or "album/live".
    pub mbz_album_type: Option<String>,
    pub compilation: Option<bool>,
    pub play_count: Option<u64>,
    pub starred: Option<bool>,
    pub rating: Option<u8>,
    /// Role name ("albumartist", "artist", ...) to participants.
    pub participants: Option<HashMap<String, Vec<NdParticipant>>>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NdSong {
    pub id: String,
    pub title: String,
    pub album: Option<String>,
    pub album_id: Option<String>,
    pub artist: Option<String>,
    pub artist_id: Option<String>,
    pub album_artist: Option<String>,
    pub album_artist_id: Option<String>,
    pub track_number: Option<u32>,
    pub disc_number: Option<u32>,
    pub year: Option<i32>,
    /// Seconds (float).
    pub duration: Option<f64>,
    pub bit_rate: Option<u32>,
    pub suffix: Option<String>,
    pub genre: Option<String>,
    pub genres: Option<Vec<NdGenre>>,
    pub play_count: Option<u64>,
    pub starred: Option<bool>,
    pub rating: Option<u8>,
    pub has_cover_art: Option<bool>,
    #[serde(rename = "mbzRecordingID")]
    pub mbz_recording_id: Option<String>,
    pub mbz_artist_id: Option<String>,
    pub mbz_album_artist_id: Option<String>,
    pub rg_album_gain: Option<f32>,
    pub rg_album_peak: Option<f32>,
    pub rg_track_gain: Option<f32>,
    pub rg_track_peak: Option<f32>,
    pub participants: Option<HashMap<String, Vec<NdParticipant>>>,
}
