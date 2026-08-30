use anyhow::{Context, Result};
use crossbeam_channel::bounded;
use lympha_client::Client;
use lympha_core::config::EngineConfig;
use lympha_protocol::{ClientMessage, ServerMessage};
use lympha_server::Server;

fn main() -> Result<()> {
    lympha_core::logging::init();
    let config_path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "config.toml".to_string());
    let config = EngineConfig::load_or_create(&config_path)
        .with_context(|| format!("config `{config_path}`"))?;
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "lympha starting");

    let (to_server, from_client) = bounded::<ClientMessage>(1024);
    let (to_client, from_server) = bounded::<ServerMessage>(4096);

    let server_config = config.clone();
    let server_thread = std::thread::Builder::new()
        .name("lympha-server".to_string())
        .spawn(move || {
            let mut server = Server::new(server_config, from_client, to_client);
            server.run();
        })
        .context("failed to spawn server thread")?;

    let client_result = Client::run(config, to_server.clone(), from_server);
    let _ = to_server.send(ClientMessage::Shutdown);
    server_thread
        .join()
        .map_err(|_| anyhow::anyhow!("server thread panicked"))?;
    client_result
}
