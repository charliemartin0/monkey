//! Routes: the JSON the window and the CLI speak.

use monkey_core::{Store, StoreError};
use serde_json::{json, Value};

use crate::http::{Request, Response};

pub struct Api {
    pub store: Store,
}

enum ApiError {
    Status(u16, String),
    Store(StoreError),
}

impl From<StoreError> for ApiError {
    fn from(error: StoreError) -> Self {
        ApiError::Store(error)
    }
}

impl ApiError {
    fn into_response(self) -> Response {
        match self {
            ApiError::Status(status, message) => Response::error(status, message),
            ApiError::Store(error) => {
                let status = match error {
                    StoreError::NotFound { .. } => 404,
                    StoreError::AlreadyExists { .. } => 409,
                    StoreError::Invalid(_) => 400,
                    _ => 500,
                };
                Response::error(status, error.to_string())
            }
        }
    }
}

fn bad(message: impl Into<String>) -> ApiError {
    ApiError::Status(400, message.into())
}

impl Api {
    pub fn handle(&self, request: &Request) -> Response {
        let segments: Vec<&str> = request.path.split('/').filter(|s| !s.is_empty()).collect();
        match self.route(request, &segments) {
            Ok(response) => response,
            Err(error) => error.into_response(),
        }
    }

    fn route(&self, request: &Request, segments: &[&str]) -> Result<Response, ApiError> {
        let store = &self.store;
        match (request.method.as_str(), segments) {
            ("GET", ["health"]) => Ok(Response::ok(&json!({
                "ok": true,
                "version": env!("CARGO_PKG_VERSION"),
            }))),
            ("GET", ["projects"]) => {
                let projects = store.list_projects()?;
                Ok(Response::ok(&json!({ "projects": projects })))
            }
            ("POST", ["projects"]) => {
                let folder = self.folder(&request.body)?;
                let project = store.create_project(std::path::Path::new(&folder))?;
                Ok(Response::json(201, &json!(project)))
            }
            ("GET", ["projects", id]) => {
                let project = store.project(id)?;
                Ok(Response::ok(&json!(project)))
            }
            ("GET", ["projects", id, "threads", thread]) => {
                let entries = store.transcript(id, thread)?;
                Ok(Response::ok(&json!({ "entries": entries })))
            }
            ("GET", ["projects", id, "plans"]) => {
                let plans = store.list_plans(id)?;
                Ok(Response::ok(&json!({ "plans": plans })))
            }
            _ => Err(ApiError::Status(
                404,
                format!("{} {} is not a route", request.method, request.path),
            )),
        }
    }

    fn folder(&self, body: &str) -> Result<String, ApiError> {
        let value: Value = serde_json::from_str(body)
            .map_err(|_| bad("body must be JSON: {\"folder\": \"/path\"}"))?;
        match value.get("folder").and_then(Value::as_str) {
            Some(folder) if !folder.is_empty() => Ok(folder.to_string()),
            _ => Err(bad("body must name a folder")),
        }
    }
}
