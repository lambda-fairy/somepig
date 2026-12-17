use std::error::Error;

mod cli;
mod filesystem;
mod reload;
mod server;

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    server::run().await
}
