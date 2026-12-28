#[cfg(feature = "compare-boa")]
#[path = "boa.rs"]
mod engine;
#[cfg(not(feature = "compare-boa"))]
#[path = "quickjs.rs"]
mod engine;

const SDK: &str = include_str!("sdk.js");

#[link(wasm_import_module = "artifacts")]
unsafe extern "C" {
    fn load(source: *mut u8, input: *mut u8);
    fn exchange(request: *const u8, len: usize, reply: *mut u8, capacity: usize) -> usize;
}

fn broker(request: String) -> String {
    let mut reply = vec![0; 256 * 1024];
    // The host checks both ranges and caps its write at reply.len().
    let len = unsafe {
        exchange(
            request.as_ptr(),
            request.len(),
            reply.as_mut_ptr(),
            reply.len(),
        )
    };
    reply.truncate(len);
    String::from_utf8(reply).unwrap()
}

#[unsafe(no_mangle)]
pub extern "C" fn invoke(source_len: usize, input_len: usize, validate: u32) -> u64 {
    let mut source = vec![0; source_len];
    let mut input = vec![0; input_len];
    // Only the trusted worker calls invoke. It writes exactly the announced byte counts.
    unsafe { load(source.as_mut_ptr(), input.as_mut_ptr()) };
    let Some(output) = engine::run(
        String::from_utf8(source).unwrap(),
        String::from_utf8(input).unwrap(),
        validate != 0,
    ) else {
        return 0;
    };
    // The host drops this whole instance immediately after it copies the result.
    let output = output.leak();
    ((output.len() as u64) << 32) | output.as_ptr() as u64
}
