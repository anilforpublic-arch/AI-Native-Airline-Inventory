use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use jsonwebtoken::{decode, decode_header, Algorithm, DecodingKey, Validation};
use jwks::Jwks;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug)]
pub struct AuthConfig {
    pub issuer: String,
    pub audience: String,
    pub jwks_endpoint: String,
    pub access_token_ttl: Duration,
    pub refresh_token_ttl: Duration,
}

impl AuthConfig {
    pub fn from_env() -> Result<Self> {
        Ok(Self {
            issuer: std::env::var("AUTH_ISSUER")
                .unwrap_or_else(|_| "https://auth.airline.com".to_string()),
            audience: std::env::var("AUTH_AUDIENCE").unwrap_or_else(|_| "airline-api".to_string()),
            jwks_endpoint: std::env::var("JWKS_ENDPOINT")
                .unwrap_or_else(|_| "https://auth.airline.com".to_string()),
            access_token_ttl: Duration::from_secs(
                std::env::var("ACCESS_TOKEN_TTL")
                    .unwrap_or_else(|_| "900".to_string())
                    .parse()?,
            ),
            refresh_token_ttl: Duration::from_secs(
                std::env::var("REFRESH_TOKEN_TTL")
                    .unwrap_or_else(|_| "604800".to_string())
                    .parse()?,
            ),
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TokenClaims {
    pub sub: String,
    pub iss: String,
    pub aud: String,
    pub exp: u64,
    pub iat: u64,
    pub roles: Vec<String>,
    pub client_id: Option<String>,
    pub scope: Option<String>,
}

impl TokenClaims {
    pub fn has_role(&self, role: &str) -> bool {
        self.roles.iter().any(|r| r == role)
    }

    pub fn has_any_role(&self, roles: &[&str]) -> bool {
        roles.iter().any(|r| self.has_role(r))
    }
}

pub async fn verify_token(
    jwks: &Arc<Jwks>,
    token: &str,
    config: &AuthConfig,
) -> Result<TokenClaims> {
    // Decode header to get key ID
    let header = decode_header(token).context("Failed to decode token header")?;
    let kid = header
        .kid
        .ok_or_else(|| anyhow::anyhow!("Missing key ID in token header"))?;

    // Get the key from JWKS
    let key = jwks
        .get(&kid)
        .await
        .context("Failed to fetch JWKS")?
        .ok_or_else(|| anyhow::anyhow!("Key not found in JWKS: {}", kid))?;

    let decoding_key = DecodingKey::from_rsa_components(&key.n, &key.e)
        .context("Failed to create decoding key")?;

    let mut validation = Validation::new(Algorithm::RS256);
    validation.set_audience(&[&config.audience]);
    validation.set_issuer(&[&config.issuer]);
    validation.validate_exp = true;
    validation.leeway = 60; // 60 seconds clock skew tolerance

    let token_data = decode::<TokenClaims>(token, &decoding_key, &validation)
        .context("Failed to decode token")?;

    // Verify token is not expired
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    if token_data.claims.exp < now {
        return Err(anyhow::anyhow!("Token expired"));
    }

    Ok(token_data.claims)
}

pub fn create_access_token(
    claims: &TokenClaims,
    config: &AuthConfig,
    encoding_key: &jsonwebtoken::EncodingKey,
) -> Result<String> {
    let mut claims = claims.clone();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();

    claims.iat = now;
    claims.exp = now + config.access_token_ttl.as_secs();

    let token = jsonwebtoken::encode(
        &jsonwebtoken::Header::new(Algorithm::RS256),
        &claims,
        encoding_key,
    )
    .context("Failed to encode access token")?;

    Ok(token)
}

pub fn create_refresh_token(
    subject: &str,
    client_id: Option<String>,
    config: &AuthConfig,
    encoding_key: &jsonwebtoken::EncodingKey,
) -> Result<String> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();

    let claims = TokenClaims {
        sub: subject.to_string(),
        iss: config.issuer.clone(),
        aud: config.audience.clone(),
        exp: now + config.refresh_token_ttl.as_secs(),
        iat: now,
        roles: vec![],
        client_id,
        scope: Some("offline_access".to_string()),
    };

    let token = jsonwebtoken::encode(
        &jsonwebtoken::Header::new(Algorithm::RS256),
        &claims,
        encoding_key,
    )
    .context("Failed to encode refresh token")?;

    Ok(token)
}

#[derive(Debug, Serialize, Deserialize)]
pub struct TokenRequest {
    pub grant_type: String,
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
    pub code: Option<String>,
    pub redirect_uri: Option<String>,
    pub code_verifier: Option<String>,
    pub refresh_token: Option<String>,
    pub scope: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct TokenResponse {
    pub access_token: String,
    pub token_type: String,
    pub expires_in: u64,
    pub refresh_token: Option<String>,
    pub scope: Option<String>,
}
