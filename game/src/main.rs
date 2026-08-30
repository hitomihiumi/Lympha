use anyhow::{Context, Result};
use crossbeam_channel::bounded;
use lympha_client::Client;
use lympha_core::config::EngineConfig;
use lympha_core::localization::Localization;
use lympha_protocol::{ClientMessage, ServerMessage};
use lympha_script::ScriptHost;
use lympha_server::Server;
use lympha_world::block::BlockRegistry;
use std::path::Path;
use std::sync::Arc;

fn main() -> Result<()> {
    lympha_core::logging::init();
    let config_path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "config.toml".to_string());
    let config = EngineConfig::load_or_create(&config_path)
        .with_context(|| format!("config `{config_path}`"))?;
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "lympha starting");

    let mut host = ScriptHost::new(
        &config.mods.dir,
        config.mods.memory_limit_mb.saturating_mul(1024 * 1024),
    )
    .map_err(|error| anyhow::anyhow!("failed to initialize lua mods: {error}"))?;
    let registry = {
        let mut registry = BlockRegistry::builtin();
        for def in host.block_definitions() {
            let block = def.clone().into_block_def();
            match registry.register(block) {
                Ok(id) => tracing::info!(block = %def.name, id = id.0, "mod block registered"),
                Err(_) => {
                    tracing::debug!(block = %def.name, "mod attaches callbacks to builtin block")
                }
            }
        }
        Arc::new(registry)
    };
    tracing::info!(
        mods = host.mod_count(),
        blocks = registry.len(),
        "mods loaded"
    );

    let (to_server, from_client) = bounded::<ClientMessage>(1024);
    let (to_client, from_server) = bounded::<ServerMessage>(4096);

    let loc = Arc::new(Localization::load_or_empty(
        Path::new("assets/locales").join(format!("{}.toml", config.locale)),
    ));
    tracing::info!(
        locale = %config.locale,
        strings = loc.len(),
        "localization loaded"
    );

    let server_config = config.clone();
    let server_registry = Arc::clone(&registry);
    let server_thread = std::thread::Builder::new()
        .name("lympha-server".to_string())
        .spawn(move || {
            let mut server =
                Server::new(server_config, server_registry, host, from_client, to_client);
            server.run();
        })
        .context("failed to spawn server thread")?;

    let client_result = Client::run(
        config,
        Arc::clone(&registry),
        loc,
        to_server.clone(),
        from_server,
    );
    let _ = to_server.send(ClientMessage::Shutdown);
    server_thread
        .join()
        .map_err(|_| anyhow::anyhow!("server thread panicked"))?;
    client_result
}
