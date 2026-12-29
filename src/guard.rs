//! A panic is a fault of ours. It ends one request or one round of a background task, and nothing beside it.
use std::{panic::AssertUnwindSafe, time::Duration};

use axum::{extract::Request, http::StatusCode, middleware::Next, response::{IntoResponse, Response}};
use futures_util::FutureExt;

use crate::Fault;

const FAILED: Fault = Fault(
    StatusCode::INTERNAL_SERVER_ERROR,
    "INTERNAL_ERROR",
    "Calendar could not complete the request.",
);

/// Log where a panic happened, but not its message: that can contain text of a member's file.
pub(crate) fn quiet_panics() {
    std::panic::set_hook(Box::new(|info| {
        let place = info.location().map(|at| format!("{}:{}", at.file(), at.line())).unwrap_or_default();
        eprintln!("Calendar stopped a task after an internal fault at {place}");
    }));
}

/// Answer a request whose handler panicked. Without this the connection ends, with every request that shares it.
pub(crate) async fn answer(request: Request, next: Next) -> Response {
    AssertUnwindSafe(next.run(request)).catch_unwind().await.unwrap_or_else(|_| FAILED.into_response())
}

/// Run a background task, and start it again after a panic.
pub(crate) async fn restarted<F: Future<Output = ()>>(name: &str, mut task: impl FnMut() -> F) {
    while AssertUnwindSafe(task()).catch_unwind().await.is_err() {
        eprintln!("Calendar {name} starts again after an internal fault");
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, body::Body, middleware::from_fn, routing::get};
    use tower::ServiceExt;

    #[tokio::test]
    async fn a_panic_in_a_handler_becomes_an_answer() {
        async fn broken() -> &'static str {
            panic!("fixture")
        }
        let app = Router::new().route("/broken", get(broken)).route("/", get(async || "ok")).layer(from_fn(answer));
        let get = |path| Request::get(path).body(Body::empty()).unwrap();
        let broken = app.clone().oneshot(get("/broken")).await.unwrap();
        assert_eq!(broken.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(app.oneshot(get("/")).await.unwrap().status(), StatusCode::OK);
    }

    #[tokio::test(start_paused = true)]
    async fn a_background_task_starts_again_after_a_panic() {
        let runs = std::cell::Cell::new(0);
        restarted("fixture", || {
            runs.set(runs.get() + 1);
            let run = runs.get();
            async move { assert!(run > 2, "fixture") }
        }).await;
        assert_eq!(runs.get(), 3);
    }
}
