//! Messages between the client and the server.
//!
//! Both run in the same process for now, over channels, so nothing here is
//! serialized. The split is kept honest anyway: the client never reaches into
//! the world, and the server never touches the renderer.

use lympha_core::worlds::GameMode;
use lympha_world::{BlockPos, ChunkPos};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
pub enum ClientMessage {
    Ping { id: u64, sent_at: Duration },
    Shutdown,
    RequestChunk { pos: ChunkPos },
    SetTickRate { tps: u32 },
    SetBlock { pos: BlockPos, block: u16 },
    /// Open a saved world by directory name, closing whatever was open.
    OpenWorld { slug: String },
    /// Save the open world and close it. The server stays up.
    LeaveWorld,
    /// Where the player is now, so the world resumes where it was left.
    PlayerMoved {
        position: [f32; 3],
        yaw: f32,
        pitch: f32,
        game_mode: GameMode,
        /// Current survival health, so it survives the session.
        health: f32,
    },
    /// Jump the clock. `fraction` is 0..1 across one day.
    SetTime { fraction: f32 },
    /// Flush every changed column to disk now.
    SaveNow,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ServerMessage {
    Pong { id: u64, sent_at: Duration },
    TickReport { tick: u64, tps: f32 },
    ChunkData { pos: ChunkPos, blocks: Vec<u16> },
    /// A block changed. The state rides along so fluid levels survive the
    /// trip; plain blocks always carry zero.
    BlockUpdate { pos: BlockPos, block: u16, state: u8 },
    TimeOfDay { fraction: f32 },
    /// A world finished opening. Carries everything the client needs to place
    /// the player and set up the session.
    WorldReady {
        slug: String,
        name: String,
        seed: u64,
        game_mode: GameMode,
        spawn: [f32; 3],
        yaw: f32,
        pitch: f32,
        day_fraction: f32,
        /// Health to resume with, per the saved state.
        health: f32,
    },
    /// The open world was saved and closed.
    WorldClosed,
    /// A line for the chat, from the server or from a command it ran.
    Notice { text: String },
}
