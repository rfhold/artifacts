use wasmtime::{Config, Engine, Result};

pub const MEMORY_LIMIT: usize = 32 * 1024 * 1024;

pub fn engine(target: &str) -> Result<Engine> {
    let mut config = Config::new();
    config
        .target(target)?
        .consume_fuel(true)
        .wasm_backtrace_max_frames(None)
        .max_wasm_stack(512 * 1024)
        .memory_reservation(MEMORY_LIMIT as u64)
        .memory_reservation_for_growth(0);
    Engine::new(&config)
}
