use lympha_world::{BlockPos, ChunkPos};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientMessage {
    Ping { id: u64, sent_at: Duration },
    Shutdown,
    RequestChunk { pos: ChunkPos },
    SetTickRate { tps: u32 },
    SetBlock { pos: BlockPos, block: u16 },
}

#[derive(Debug, Clone, PartialEq)]
pub enum ServerMessage {
    Pong { id: u64, sent_at: Duration },
    TickReport { tick: u64, tps: f32 },
    ChunkData { pos: ChunkPos, blocks: Vec<u16> },
    BlockUpdate { pos: BlockPos, block: u16 },
    TimeOfDay { fraction: f32 },
}
