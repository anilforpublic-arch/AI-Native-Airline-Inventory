use std::sync::Arc;

use axum::{
    extract::{ConnectInfo, State},
    http::{HeaderMap, StatusCode},
    middleware::Next,
    response::Response,
};
use governor::{Quota, RateLimiter};
use std::net::SocketAddr;
use std::num::NonZeroU32;

#[derive(Clone)]
pub struct RateLimitLayer {
    limiter: Arc<
        RateLimiter<
            std::sync::Mutex<()>,
            governor::state::InMemoryState,
            governor::clock::DefaultClock,
        >,
    >,
}

impl RateLimitLayer {
    pub fn new(
        limiter: Arc<
            RateLimiter<
                std::sync::Mutex<()>,
                governor::state::InMemoryState,
                governor::clock::DefaultClock,
            >,
        >,
    ) -> Self {
        Self { limiter }
    }
}

impl<S> tower::Layer<S> for RateLimitLayer {
    type Service = RateLimitMiddleware<S>;

    fn layer(&self, inner: S) -> Self::Service {
        RateLimitMiddleware {
            inner,
            limiter: self.limiter.clone(),
        }
    }
}

#[derive(Clone)]
pub struct RateLimitMiddleware<S> {
    inner: S,
    limiter: Arc<
        RateLimiter<
            std::sync::Mutex<()>,
            governor::state::InMemoryState,
            governor::clock::DefaultClock,
        >,
    >,
}

impl<S, B> tower::Service<axum::http::Request<B>> for RateLimitMiddleware<S>
where
    S: tower::Service<axum::http::Request<B>, Response = Response> + Clone + Send + 'static,
    S::Future: Send + 'static,
    B: Send + 'static,
{
    type Response = S::Response;
    type Error = S::Error;
    type Future = std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<Self::Response, Self::Error>> + Send>,
    >;

    fn poll_ready(
        &mut self,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, mut request: axum::http::Request<B>) -> Self::Future {
        // Check rate limit
        let limiter = self.limiter.clone();

        // Extract client identifier (API key or IP)
        let client_id = extract_client_id(&request);

        // Try to check rate limit
        let allowed = limiter.check_key(&client_id).is_ok();

        if !allowed {
            return Box::pin(async move {
                let mut response = Response::builder()
                    .status(StatusCode::TOO_MANY_REQUESTS)
                    .body(axum::body::Body::from("Rate limit exceeded"))
                    .unwrap();
                Ok(response)
            });
        }

        let clone = self.inner.clone();
        let mut inner = std::mem::replace(&mut self.inner, clone);

        Box::pin(async move { inner.call(request).await })
    }
}

fn extract_client_id<B>(request: &axum::http::Request<B>) -> String {
    // Try to get API key from header
    if let Some(api_key) = request.headers().get("X-API-Key") {
        if let Ok(key) = api_key.to_str() {
            return format!("apikey:{}", key);
        }
    }

    // Try to get Authorization header (for user-based rate limiting)
    if let Some(auth) = request.headers().get("Authorization") {
        if let Ok(auth_str) = auth.to_str() {
            if auth_str.starts_with("Bearer ") {
                return format!("user:{}", &auth_str[7..20]); // Truncate for privacy
            }
        }
    }

    // Fall back to IP address
    request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|addr| format!("ip:{}", addr.0))
        .unwrap_or_else(|| "unknown".to_string())
}

pub fn create_rate_limiter(
    requests_per_minute: u32,
) -> Arc<
    RateLimiter<
        std::sync::Mutex<()>,
        governor::state::InMemoryState,
        governor::clock::DefaultClock,
    >,
> {
    let quota = Quota::per_minute(NonZeroU32::new(requests_per_minute).unwrap());
    Arc::new(RateLimiter::direct(quota))
}
