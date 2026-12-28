use boa_engine::{
    Context, JsString, JsValue, Module, NativeFunction, Source, builtins::promise::PromiseState,
    context::time::FixedClock, js_string, module::IdleModuleLoader, object::FunctionObjectBuilder,
    object::builtins::JsPromise,
};
use std::rc::Rc;

// Deterministic seed for the comparison fixtures. No ambient entropy import.
#[unsafe(no_mangle)]
unsafe fn __getrandom_v03_custom(dest: *mut u8, len: usize) -> Result<(), getrandom::Error> {
    unsafe { dest.write_bytes(42, len) };
    Ok(())
}

pub fn run(source: String, input: String, validate: bool) -> Option<String> {
    let ctx = &mut Context::builder()
        .clock(Rc::new(FixedClock::from_millis(0)))
        .module_loader(Rc::new(IdleModuleLoader))
        .build()
        .ok()?;
    let dispatch = ctx
        .eval(Source::from_bytes(super::SDK))
        .ok()?
        .as_callable()?;
    let module = Module::parse(Source::from_bytes(&source), None, ctx).ok()?;
    let ready = module.load_link_evaluate(ctx);
    ctx.run_jobs().ok()?;
    if !matches!(ready.state(), PromiseState::Fulfilled(_)) {
        return None;
    }
    let handler = module.namespace(ctx).get(js_string!("default"), ctx).ok()?;
    handler.as_callable()?;
    if validate {
        return Some("true".into());
    }
    let rpc = NativeFunction::from_fn_ptr(|_, args, _| {
        let request = args[0].as_string().unwrap().to_std_string_escaped();
        Ok(JsString::from(super::broker(request)).into())
    });
    let rpc = FunctionObjectBuilder::new(ctx.realm(), rpc).build();
    let args = [handler, JsString::from(input).into(), rpc.into()];
    let value = dispatch.call(&JsValue::undefined(), &args, ctx).ok()?;
    let result = JsPromise::from_object(value.as_object()?).ok()?;
    ctx.run_jobs().ok()?;
    match result.state() {
        PromiseState::Fulfilled(value) => Some(value.as_string()?.to_std_string_escaped()),
        _ => None,
    }
}
