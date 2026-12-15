//! Runs the test server by itself, for trying things out by hand.
//!
//! Usage: `nexload-testserver [PORT] [TOTAL_BYTES_PER_SECOND]`
//!
//! Any URL of the form `/file/<size>?conn_bps=..&ranges=0` works without setup.
//! See `FileSpec::from_query` for the parameters.

use nexload_testserver::TestServer;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let port = args.next().map_or(Ok(8099), |p| p.parse())?;
    let total_bps = args.next().map(|b| b.parse()).transpose()?;
    let server = TestServer::bind(port, total_bps, false).await?;
    println!("listening on {}", server.url("/"));
    println!("try {}", server.url("/file/104857600?conn_bps=2000000"));
    server.run_forever().await;
    Ok(())
}
