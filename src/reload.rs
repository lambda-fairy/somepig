use std::{io, path::Path, time::Duration};

use axum::{
    body::Body,
    extract::{Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use notify_debouncer_mini::{
    DebouncedEventBatch, Debouncer, new_debouncer,
    notify::{RecommendedWatcher, RecursiveMode},
};
use serde::Deserialize;
use tokio::sync::watch;

#[derive(Clone)]
pub(crate) struct ReloadState {
    reload_rx: watch::Receiver<u64>,
}

impl ReloadState {
    pub(crate) fn new() -> (watch::Sender<u64>, ReloadState) {
        let (reload_tx, reload_rx) = watch::channel(0);
        (reload_tx, ReloadState { reload_rx })
    }

    pub(crate) fn generation(&self) -> u64 {
        *self.reload_rx.borrow()
    }
}

#[derive(Deserialize)]
pub(crate) struct ReloadQuery {
    generation: u64,
}

pub(crate) async fn reload(
    State(state): State<ReloadState>,
    Query(query): Query<ReloadQuery>,
) -> Response {
    let mut receiver = state.reload_rx;
    if *receiver.borrow_and_update() != query.generation {
        return Response::new(Body::from("reload"));
    }

    match receiver.changed().await {
        Ok(_) => Response::new(Body::from("reload")),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

fn create_watcher(
    directory: &Path,
    reload_tx: watch::Sender<u64>,
) -> io::Result<Debouncer<RecommendedWatcher>> {
    let mut debouncer = new_debouncer(Duration::from_millis(100), move |result| {
        if matches!(
            result,
            Ok(DebouncedEventBatch::Events(_)) | Ok(DebouncedEventBatch::Rescan)
        ) {
            reload_tx.send_modify(|generation| {
                *generation = generation.wrapping_add(1);
            });
        }
    })
    .map_err(io::Error::other)?;
    debouncer
        .watcher()
        .watch(directory, RecursiveMode::Recursive)
        .map_err(io::Error::other)?;
    Ok(debouncer)
}

pub(crate) fn start(directory: &Path) -> io::Result<(Debouncer<RecommendedWatcher>, ReloadState)> {
    let (reload_tx, state) = ReloadState::new();
    let watcher = create_watcher(directory, reload_tx)?;
    Ok((watcher, state))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn reloads_when_the_generation_is_stale() {
        let directory =
            std::env::temp_dir().join(format!("somepig-reload-test-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();

        let (reload_tx, state) = ReloadState::new();
        reload_tx.send_modify(|generation| {
            *generation = generation.wrapping_add(1);
        });

        let response = reload(State(state), Query(ReloadQuery { generation: 0 })).await;
        assert_eq!(response.status(), StatusCode::OK);

        std::fs::remove_dir_all(directory).unwrap();
    }
}
