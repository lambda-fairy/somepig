use std::{
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

use cap_std::{
    ambient_authority,
    fs::{Dir, File},
};
use percent_encoding::percent_decode_str;
use tokio::{fs::File as TokioFile, task::spawn_blocking};

pub(crate) struct Root {
    dir: Arc<Dir>,
}

impl Root {
    pub(crate) async fn open(directory: &Path) -> io::Result<Self> {
        let directory = directory.to_owned();
        let dir = spawn_blocking(move || Dir::open_ambient_dir(directory, ambient_authority()))
            .await
            .map_err(io::Error::other)??;

        Ok(Self { dir: Arc::new(dir) })
    }

    pub(crate) async fn open_request(
        &self,
        request_path: &str,
    ) -> io::Result<(TokioFile, PathBuf)> {
        let request_path = parse_request_path(request_path)?;
        let root_dir = Arc::clone(&self.dir);
        let (file, path) = spawn_blocking(move || open_request_file(root_dir, request_path))
            .await
            .map_err(io::Error::other)??;

        Ok((TokioFile::from_std(file.into_std()), path))
    }
}

fn open_request_file(root_dir: Arc<Dir>, request_path: String) -> io::Result<(File, PathBuf)> {
    let file = root_dir.open(&request_path)?;
    let path = PathBuf::from(&request_path);

    if file.metadata()?.is_dir() {
        let index = root_dir.open_dir(&request_path)?.open("index.html")?;
        return open_regular_file(index, path.join("index.html"));
    }

    open_regular_file(file, path)
}

fn open_regular_file(file: impl Into<File>, path: PathBuf) -> io::Result<(File, PathBuf)> {
    let file = file.into();
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "requested path is not a regular file",
        ));
    }

    Ok((file, path))
}

fn parse_request_path(request_path: &str) -> io::Result<String> {
    let decoded = percent_decode_str(request_path)
        .decode_utf8()
        .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    if decoded.contains('\0') {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }

    let path = decoded.trim_start_matches('/');
    if path.is_empty() {
        Ok(".".to_owned())
    } else {
        Ok(path.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_request_path() {
        assert_eq!(parse_request_path("/foo//./bar").unwrap(), "foo//./bar");
        assert_eq!(parse_request_path("/").unwrap(), ".");
    }

    #[tokio::test]
    async fn serves_regular_files_and_indexes() {
        let directory =
            std::env::temp_dir().join(format!("somepig-serve-test-{}", std::process::id()));
        std::fs::create_dir_all(directory.join("nested")).unwrap();
        std::fs::write(directory.join("index.html"), "root").unwrap();
        std::fs::write(directory.join("nested/index.html"), "nested").unwrap();

        let root = Root::open(&directory).await.unwrap();
        assert_eq!(
            read_file(root.open_request("/").await.unwrap().0).await,
            b"root"
        );
        assert_eq!(
            read_file(root.open_request("/nested").await.unwrap().0).await,
            b"nested"
        );

        std::fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    async fn rejects_paths_outside_the_root() {
        let directory =
            std::env::temp_dir().join(format!("somepig-beneath-test-{}", std::process::id()));
        let outside =
            std::env::temp_dir().join(format!("somepig-outside-test-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret"), "secret").unwrap();

        let root = Root::open(&directory).await.unwrap();
        let outside_name = outside.file_name().unwrap().to_string_lossy();
        assert!(
            root.open_request(&format!("/../{outside_name}/secret"))
                .await
                .is_err()
        );

        std::fs::remove_dir_all(directory).unwrap();
        std::fs::remove_dir_all(outside).unwrap();
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn follows_symlinks_within_the_root() {
        let directory =
            std::env::temp_dir().join(format!("somepig-symlink-test-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join("target"), "secret").unwrap();
        std::os::unix::fs::symlink("target", directory.join("link")).unwrap();

        let root = Root::open(&directory).await.unwrap();
        assert_eq!(
            read_file(root.open_request("/link").await.unwrap().0).await,
            b"secret"
        );

        std::fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn rejects_symlinks_outside_the_root() {
        let directory =
            std::env::temp_dir().join(format!("somepig-symlink-root-test-{}", std::process::id()));
        let outside =
            std::env::temp_dir().join(format!("somepig-symlink-out-test-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret"), "secret").unwrap();
        std::os::unix::fs::symlink(outside.join("secret"), directory.join("link")).unwrap();

        let root = Root::open(&directory).await.unwrap();
        assert!(root.open_request("/link").await.is_err());

        std::fs::remove_dir_all(directory).unwrap();
        std::fs::remove_dir_all(outside).unwrap();
    }

    async fn read_file(mut file: TokioFile) -> Vec<u8> {
        use tokio::io::AsyncReadExt;

        let mut contents = Vec::new();
        file.read_to_end(&mut contents).await.unwrap();
        contents
    }
}
