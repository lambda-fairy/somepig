use std::{error::Error, io, path::Path, sync::Arc, time::Duration};

use axum::{
    Router,
    body::{Body, Bytes},
    extract::{OriginalUri, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
};
use futures_util::{StreamExt, stream};
use notify_debouncer_mini::{
    DebouncedEventBatch, Debouncer, new_debouncer,
    notify::{RecommendedWatcher, RecursiveMode},
};
use serde::Deserialize;
use tokio::{net::TcpListener, sync::watch};
use tokio_util::io::ReaderStream;

use crate::{cli, filesystem::Root};

const RELOAD_PATH: &str = "/__somepig_reload";
const HOT_RELOAD_SCRIPT: &str = r#"<script>
(async () => {
  for (;;) {
    try {
      await fetch("/__somepig_reload?generation={generation}", { cache: "no-store" });
      location.reload();
      return;
    } catch (_) {
      await new Promise(resolve => setTimeout(resolve, 1000));
    }
  }
})();
</script>"#;

#[derive(Clone)]
struct AppState {
    root: Arc<Root>,
    reload_rx: watch::Receiver<u64>,
}

#[derive(Deserialize)]
struct ReloadQuery {
    generation: u64,
}

async fn reload(State(state): State<AppState>, Query(query): Query<ReloadQuery>) -> Response {
    let mut receiver = state.reload_rx.clone();
    if *receiver.borrow_and_update() != query.generation {
        return Response::new(Body::from("reload"));
    }

    match receiver.changed().await {
        Ok(_) => Response::new(Body::from("reload")),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn serve_file(State(state): State<AppState>, OriginalUri(uri): OriginalUri) -> Response {
    let generation = *state.reload_rx.borrow();
    let (file, path) = match state.root.open_request(uri.path()).await {
        Ok(result) => result,
        Err(error) => return file_error(error),
    };

    let content_type = mime_guess::from_path(path).first_or_octet_stream();
    let stream = ReaderStream::new(file);
    let body = if content_type == mime_guess::mime::TEXT_HTML {
        let script = HOT_RELOAD_SCRIPT.replace("{generation}", &generation.to_string());
        let script =
            stream::once(
                async move { Ok::<_, io::Error>(Bytes::copy_from_slice(script.as_bytes())) },
            );
        Body::from_stream(stream.chain(script))
    } else {
        Body::from_stream(stream)
    };
    let mut response = Response::new(body);
    response.headers_mut().insert(
        axum::http::header::CONTENT_TYPE,
        content_type
            .essence_str()
            .parse()
            .expect("mime type is a valid header value"),
    );

    response
}

fn file_error(error: io::Error) -> Response {
    let status = match error.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::InvalidInput | io::ErrorKind::PermissionDenied => {
            StatusCode::NOT_FOUND
        }
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    (status, error.to_string()).into_response()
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

pub(crate) async fn run() -> Result<(), Box<dyn Error>> {
    let args = cli::parse();
    let root = Arc::new(Root::open(&args.directory).await?);
    let (reload_tx, reload_rx) = watch::channel(0_u64);
    let _watcher = create_watcher(&args.directory, reload_tx.clone())?;

    let state = AppState { root, reload_rx };
    let app = Router::new()
        .route(RELOAD_PATH, get(reload))
        .fallback(get(serve_file))
        .with_state(state);

    let host = if args.public { "::" } else { "::ffff:127.0.0.1" };
    let listener = TcpListener::bind((host, 0)).await?;
    let address = listener.local_addr()?;
    println!("Serving {} at http://{}", args.directory.display(), address);
    if let Err(error) = open::that_detached(format!("http://{address}")) {
        eprintln!("failed to open browser: {error}");
    }
    axum::serve(listener, app).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::to_bytes, http::Uri};

    #[tokio::test]
    async fn streams_html_and_appends_reload_script() {
        let directory =
            std::env::temp_dir().join(format!("somepig-server-test-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join("index.html"), "root").unwrap();

        let root = Arc::new(Root::open(&directory).await.unwrap());
        let (_, reload_rx) = watch::channel(0);
        let state = AppState { root, reload_rx };
        let response = serve_file(State(state), OriginalUri(Uri::from_static("/"))).await;
        let body = to_bytes(response.into_body(), 1024).await.unwrap();

        assert!(body.starts_with(b"root"));
        assert!(body.ends_with(b"})();\n</script>"));
        assert!(
            body.windows(b"generation=0".len())
                .any(|window| window == b"generation=0")
        );

        std::fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    async fn reloads_when_the_generation_is_stale() {
        let directory =
            std::env::temp_dir().join(format!("somepig-reload-test-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();

        let root = Arc::new(Root::open(&directory).await.unwrap());
        let (reload_tx, reload_rx) = watch::channel(0_u64);
        reload_tx.send_modify(|generation| {
            *generation = generation.wrapping_add(1);
        });
        let state = AppState { root, reload_rx };

        let response = reload(State(state), Query(ReloadQuery { generation: 0 })).await;
        assert_eq!(response.status(), StatusCode::OK);

        std::fs::remove_dir_all(directory).unwrap();
    }
}
