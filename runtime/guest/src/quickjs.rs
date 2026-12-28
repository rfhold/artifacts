use rquickjs::{Context, Function, Module, Promise, Runtime};

pub fn run(source: String, input: String, validate: bool) -> Option<String> {
    let runtime = Runtime::new().ok()?;
    runtime.set_memory_limit(12 * 1024 * 1024);
    runtime.set_max_stack_size(256 * 1024);
    let context = Context::full(&runtime).ok()?;
    context.with(|ctx| {
        let dispatch: Function = ctx.eval(super::SDK).ok()?;
        let (module, ready) = Module::declare(ctx.clone(), "handler.js", source)
            .ok()?
            .eval()
            .ok()?;
        ready.finish::<()>().ok()?;
        let handler = module.get::<_, Function>("default").ok()?;
        if validate {
            return Some("true".into());
        }
        let rpc = Function::new(ctx, super::broker).ok()?;
        let result: Promise = dispatch.call((handler, input, rpc)).ok()?;
        result.finish::<String>().ok()
    })
}
