use anyhow::{Context, Result};
use crossbeam_channel::bounded;
use lympha_client::Client;
use lympha_core::config::EngineConfig;
use lympha_core::localization::Localization;
use lympha_protocol::{ClientMessage, ServerMessage};
use lympha_script::ScriptHost;
use lympha_server::Server;
use lympha_world::block::BlockRegistry;
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn find_resource_root() -> PathBuf {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd);
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.to_path_buf());
            for _ in 0..3 {
                if let Some(parent) = candidates.last().and_then(|p| p.parent()) {
                    candidates.push(parent.to_path_buf());
                }
            }
        }
    }
    for candidate in &candidates {
        if candidate.join("assets").join("locales").is_dir() {
            return candidate.clone();
        }
    }
    candidates
        .first()
        .cloned()
        .unwrap_or_else(|| PathBuf::from("."))
}

fn resolve(root: &Path, path: &str) -> PathBuf {
    let as_path = Path::new(path);
    if as_path.is_absolute() {
        as_path.to_path_buf()
    } else {
        root.join(as_path)
    }
}

fn main() -> Result<()> {
    lympha_core::logging::init();
    let root = find_resource_root();
    tracing::info!(root = %root.display(), "resource root");
    // `lympha [config.toml] [--world <name>]`. Naming a world skips the menu,
    // which is what a shortcut on the desktop wants to do.
    let mut config_path: Option<PathBuf> = None;
    let mut open_world: Option<String> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--world" | "-w" => open_world = args.next(),
            other => config_path = Some(PathBuf::from(other)),
        }
    }
    let config_path = config_path.unwrap_or_else(|| root.join("config.toml"));
    let mut config = EngineConfig::load_or_create(&config_path).with_context(|| {
        format!("config `{}`", config_path.display())
    })?;
    config.mods.dir = resolve(&root, &config.mods.dir).display().to_string();
    config.world.save_dir = resolve(&root, &config.world.save_dir)
        .display()
        .to_string();
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "lympha starting");

    let host = ScriptHost::new(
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

    let atlas_path = resolve(&root, "assets/textures/atlas.png");
    let atlas_rgba = match std::fs::read(&atlas_path) {
        Ok(bytes) => match lympha_render::atlas::decode_atlas_png(&bytes) {
            Some(data) => {
                tracing::info!(path = %atlas_path.display(), "texture atlas loaded");
                Some(data)
            }
            None => {
                tracing::warn!(
                    path = %atlas_path.display(),
                    "atlas is not a usable 64x64 PNG, using procedural fallback"
                );
                None
            }
        },
        Err(_) => None,
    };

    let (to_server, from_client) = bounded::<ClientMessage>(1024);
    let (to_client, from_server) = bounded::<ServerMessage>(4096);

    let loc = Arc::new(Localization::load_or_empty(resolve(
        &root,
        &format!("assets/locales/{}.toml", config.locale),
    )));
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

    if let Some(slug) = open_world {
        tracing::info!(world = %slug, "opening world from the command line");
        let _ = to_server.send(ClientMessage::OpenWorld { slug });
    }

    let client_result = Client::run(
        config,
        Arc::clone(&registry),
        loc,
        atlas_rgba,
        to_server.clone(),
        from_server,
    );
    let _ = to_server.send(ClientMessage::Shutdown);
    server_thread
        .join()
        .map_err(|_| anyhow::anyhow!("server thread panicked"))?;
    client_result
}
