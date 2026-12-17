use std::{error::Error, io, sync::Arc};

use axum::{
    Router,
    body::{Body, Bytes},
    extract::{FromRef, OriginalUri, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
};
use futures_util::{StreamExt, stream};
use tokio::net::TcpListener;
use tokio_util::io::ReaderStream;

use crate::{
    cli,
    filesystem::Root,
    reload::{self, ReloadState},
};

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

struct AppState {
    root: Root,
    reload: ReloadState,
}

impl FromRef<Arc<AppState>> for ReloadState {
    fn from_ref(state: &Arc<AppState>) -> Self {
        state.reload.clone()
    }
}

async fn serve_file(State(state): State<Arc<AppState>>, OriginalUri(uri): OriginalUri) -> Response {
    let generation = state.reload.generation();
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

pub(crate) async fn run() -> Result<(), Box<dyn Error>> {
    let args = cli::parse();
    let root = Root::open(&args.directory).await?;
    let (_watcher, reload) = reload::start(&args.directory)?;

    let state = Arc::new(AppState { root, reload });
    let app = Router::new()
        .route(RELOAD_PATH, get(reload::reload))
        .fallback(get(serve_file))
        .with_state(state);

    let host = if args.public {
        "::"
    } else {
        "::ffff:127.0.0.1"
    };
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

        let root = Root::open(&directory).await.unwrap();
        let (_, reload) = ReloadState::new();
        let state = Arc::new(AppState { root, reload });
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
}
