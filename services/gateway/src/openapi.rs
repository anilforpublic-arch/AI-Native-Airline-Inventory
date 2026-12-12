use std::sync::Arc;
use utoipa::openapi::OpenApi;

#[derive(Clone)]
pub struct OpenApiSpec {
    spec: Arc<OpenApi>,
}

impl OpenApiSpec {
    pub fn new() -> Self {
        let spec = Self::build_spec();
        Self {
            spec: Arc::new(spec),
        }
    }

    pub fn get(&self) -> OpenApi {
        (*self.spec).clone()
    }

    fn build_spec() -> OpenApi {
        OpenApi::default()
    }
}
