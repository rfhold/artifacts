use super::{Call, Frame, MAX_PAYLOAD, Reply, engine, read};
use serde_json::Value;
use std::sync::mpsc::SyncSender;
use wasmtime::{
    Caller, Linker, Memory, Module, Result, Store, StoreLimits, StoreLimitsBuilder, ensure,
    format_err,
};

const GUEST: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/guest.cwasm"));
const FUEL: u64 = 250_000_000;
const MAX_CALLS: u32 = 32;

struct State {
    limits: StoreLimits,
    source: String,
    input: String,
    tx: SyncSender<Frame>,
    calls: u32,
    validate: bool,
}

fn memory(caller: &mut Caller<State>) -> Result<Memory> {
    caller
        .get_export("memory")
        .and_then(|e| e.into_memory())
        .ok_or_else(|| format_err!("missing memory"))
}

fn load(mut caller: Caller<State>, source: u32, input: u32) -> Result<()> {
    let memory = memory(&mut caller)?;
    let (bytes, state) = memory.data_and_store_mut(&mut caller);
    for (ptr, data) in [(source, &state.source), (input, &state.input)] {
        bytes
            .get_mut(ptr as usize..)
            .and_then(|tail| tail.get_mut(..data.len()))
            .ok_or_else(|| format_err!("invalid guest range"))?
            .copy_from_slice(data.as_bytes());
    }
    Ok(())
}

fn exchange(mut caller: Caller<State>, ptr: u32, len: u32, dst: u32, cap: u32) -> Result<u32> {
    ensure!(!caller.data().validate, "validation forbids effects");
    ensure!(
        len as usize <= MAX_PAYLOAD && caller.data().calls < MAX_CALLS,
        "call limit"
    );
    caller.data_mut().calls += 1;
    let memory = memory(&mut caller)?;
    let mut bytes = vec![0; len as usize];
    memory.read(&caller, ptr as usize, &mut bytes)?;
    let call: Call = serde_json::from_slice(&bytes)?;
    ensure!(call.valid(), "invalid call");
    caller
        .data()
        .tx
        .send(Frame::Call(call))
        .map_err(|_| format_err!("worker stopped"))?;
    let reply = read::<Reply>(MAX_PAYLOAD).ok_or_else(|| format_err!("invalid broker reply"))?;
    let bytes = serde_json::to_vec(&reply)?;
    ensure!(
        bytes.len() <= cap as usize && bytes.len() <= MAX_PAYLOAD,
        "reply limit"
    );
    memory.write(&mut caller, dst as usize, &bytes)?;
    Ok(bytes.len() as u32)
}

pub fn run(source: String, input: String, validate: bool, tx: SyncSender<Frame>) -> Result<Value> {
    let engine = engine::engine(env!("WORKER_TARGET"))?;
    // Only build.rs produces this embedded module. No caller supplies compiled code.
    let module = unsafe { Module::deserialize(&engine, GUEST)? };
    let mut linker = Linker::new(&engine);
    linker.func_wrap("env", "__rquickjs_host_now_us", || 0.0_f64)?;
    linker.func_wrap("artifacts", "load", load)?;
    linker.func_wrap("artifacts", "exchange", exchange)?;
    let limits = StoreLimitsBuilder::new()
        .instances(1)
        .memories(1)
        .tables(1)
        .table_elements(32_768)
        .memory_size(engine::MEMORY_LIMIT)
        .trap_on_grow_failure(true)
        .build();
    let args = (source.len() as u32, input.len() as u32, u32::from(validate));
    let mut store = Store::new(
        &engine,
        State {
            limits,
            source,
            input,
            tx,
            calls: 0,
            validate,
        },
    );
    store.limiter(|s| &mut s.limits);
    store.set_fuel(FUEL)?;
    let instance = linker.instantiate(&mut store, &module)?;
    let invoke = instance.get_typed_func::<(u32, u32, u32), u64>(&mut store, "invoke")?;
    let output = invoke.call(&mut store, args)?;
    let len = (output >> 32) as usize;
    ensure!(len > 0 && len <= MAX_PAYLOAD, "invalid result");
    let mut bytes = vec![0; len];
    let memory = instance
        .get_memory(&mut store, "memory")
        .ok_or_else(|| format_err!("missing memory"))?;
    memory.read(&store, output as u32 as usize, &mut bytes)?;
    Ok(serde_json::from_slice(&bytes)?)
}
