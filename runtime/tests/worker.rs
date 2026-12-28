use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Child, ChildStdout, Command, Stdio},
    time::{Duration, Instant},
};

struct Worker {
    child: Child,
    output: BufReader<ChildStdout>,
}

impl Worker {
    fn start(source: &str, input: Value) -> Self {
        Self::request(json!({"source":source, "input":input}))
    }

    fn request(request: Value) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_artifacts-runtime"))
            .env("ARTIFACTS_TEST_SECRET", "must-stay-outside")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        let mut worker = Self { child, output };
        worker.send(request);
        worker
    }

    fn send(&mut self, value: Value) {
        writeln!(self.child.stdin.as_mut().unwrap(), "{value}").unwrap();
    }

    fn read(&mut self) -> Value {
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        serde_json::from_str(&line).expect("expected a complete frame")
    }

    fn finish(mut self) -> Value {
        let value = self.read();
        let output = self.child.wait_with_output().unwrap();
        assert!(output.status.success());
        assert!(output.stderr.is_empty());
        assert!(self.output.buffer().is_empty());
        assert!(self.output.fill_buf().unwrap().is_empty());
        value
    }
}

fn invoke(body: &str) -> Value {
    Worker::start(
        &format!("export default async function(ctx,input) {{ {body} }}"),
        Value::Null,
    )
    .finish()
}

#[test]
fn validate_checks_module_without_invoking_handler() {
    let source =
        "export default async function(ctx) { await ctx.store('a').delete({}); throw Error(); }";
    let validate = |src: &str| Worker::request(json!({"source":src,"validate":true})).finish();
    assert_eq!(validate(source), json!({"result":true}));
    for invalid in [
        "export default async ()",
        "export const handler = 1",
        "export default 1",
        "import 'node:fs'; export default function f() {}",
        "throw Error(); export default function f() {}",
        "while(true){} export default function f() {}",
    ] {
        assert!(validate(invalid)["error"].is_string(), "{invalid}");
    }
    for bad in [
        json!({"source":source,"validate":false}),
        json!({"source":source,"validate":true,"input":{}}),
        json!({"source":source}),
    ] {
        assert_eq!(
            Worker::request(bad).finish(),
            json!({"error":"invalid request"})
        );
    }
}

#[test]
fn todo_update_and_delete_preserve_revisions() {
    let source = r#"export default async function(ctx, record) {
        const store = ctx.store("tasks");
        const {id, revision} = await store.update(record);
        return store.delete({id, revision});
    }"#;
    let record = json!({"id":"a","revision":"r1","fields":{"title":"task","completed":true}});
    let mut worker = Worker::start(source, record.clone());
    assert_eq!(
        worker.read(),
        json!({"call":"store.update","args":["tasks",record]})
    );
    let updated = json!({"id":"a","revision":"r2"});
    worker.send(json!({"result":updated}));
    assert_eq!(
        worker.read(),
        json!({"call":"store.delete","args":["tasks",updated]})
    );
    worker.send(json!({"result":{}}));
    assert_eq!(worker.finish(), json!({"result":{}}));
}

#[test]
fn object_store_forwards_pages_keys_and_broker_errors() {
    let source = r#"export default async function(ctx) {
        const store = ctx.store("articles");
        const {nextCursor} = await store.listObjects({});
        const {keys} = await store.listObjects({cursor: nextCursor});
        const article = await store.readObject({key: keys[0]});
        const denial = await store.readObject({key: keys[1]}).catch(e => e.message);
        return {article, denial};
    }"#;
    let mut worker = Worker::start(source, Value::Null);
    assert_eq!(
        worker.read(),
        json!({"call":"store.listObjects","args":["articles",{}]})
    );
    worker.send(json!({"result":{"nextCursor":"a+/b="}}));
    assert_eq!(
        worker.read(),
        json!({"call":"store.listObjects","args":["articles",{"cursor":"a+/b="}]})
    );
    let keys = ["posts/café 1.json", "private/article.json"];
    worker.send(json!({"result":{"keys":keys}}));
    let article = json!({"title":"Example"});
    for (key, reply) in [
        (keys[0], json!({"result":article})),
        (keys[1], json!({"error":"denied"})),
    ] {
        assert_eq!(
            worker.read(),
            json!({"call":"store.readObject","args":["articles",{"key":key}]})
        );
        worker.send(reply);
    }
    assert_eq!(
        worker.finish(),
        json!({"result":{"article":article,"denial":"denied"}})
    );
}

#[test]
fn pure_esm_and_promises() {
    let source = "const x = await Promise.resolve(4); export default async function(_, v) { return [x*v.a, v.text, v['__proto__']]; }";
    let input = json!({"a":5,"text":"café\n\"quoted\"", "__proto__":7});
    assert_eq!(
        Worker::start(source, input).finish(),
        json!({"result":[20,"café\n\"quoted\"",7]})
    );
    assert_eq!(invoke("return null"), json!({"result":null}));
}

#[test]
fn engine_support_for_unparenthesized_async_arrow_export() {
    let reply = Worker::start("export default async () => 42", Value::Null).finish();
    if cfg!(feature = "compare-boa") {
        assert!(reply["error"].is_string());
    } else {
        assert_eq!(reply, json!({"result":42}));
    }
}

#[test]
fn malformed_input_and_extra_invocations() {
    let source = "export default async function(_, input) { return input; }";
    let mut worker = Worker::start(source, json!({"call":"store.get","args":["t","a"]}));
    worker.send(json!({"source":source,"input":2}));
    assert_eq!(
        worker.finish(),
        json!({"result":{"call":"store.get","args":["t","a"]}})
    );

    for (source, input) in [
        ("export const a = 1".to_string(), Value::Null),
        ("export default 1".to_string(), Value::Null),
        ("export default %%".to_string(), Value::Null),
        (" ".repeat(524_289), Value::Null),
        (source.to_string(), json!("a".repeat(262_144))),
    ] {
        assert!(Worker::start(&source, input).finish()["error"].is_string());
    }
}

#[test]
fn untrusted_sdk_objects_cannot_request_unknown_operations() {
    let source = r#"export default async function(ctx) {
        Object.prototype.toJSON = () => ({ call: "admin.run", args: [] });
        return ctx.store("tasks").get("a");
    }"#;
    assert_eq!(
        Worker::start(source, Value::Null).finish(),
        json!({"error":"handler failed or exceeded limits"})
    );
}

#[test]
fn asynchronous_read_write_and_effects() {
    let source = r#"export default async function(ctx, input) {
        const db = ctx.store("tasks");
        const { title } = await db.get(input);
        const items = await db.find({ title });
        const record = await db.create({ title, count: items.length });
        await ctx.events.emit("saved", record);
        return ctx.intents.create({ action: "notify", id: record.id });
    }"#;
    let mut worker = Worker::start(source, json!("a"));
    let calls = [
        ("store.get", json!(["tasks", "a"]), json!({"title":"Test"})),
        (
            "store.find",
            json!(["tasks",{"title":"Test"}]),
            json!([1, 2]),
        ),
        (
            "store.create",
            json!(["tasks",{"title":"Test","count":2}]),
            json!({"id":"b"}),
        ),
        ("events.emit", json!(["saved",{"id":"b"}]), Value::Null),
        (
            "intents.create",
            json!([{"action":"notify","id":"b"}]),
            json!("created"),
        ),
    ];
    for (call, args, value) in calls {
        assert_eq!(worker.read(), json!({"call":call, "args":args}));
        worker.send(json!({"result":value}));
    }
    assert_eq!(worker.finish(), json!({"result":"created"}));
}

#[test]
fn paginated_mcp_and_broker_denial() {
    let source = r#"export default async function(ctx) {
        const remote = ctx.mcp("remote");
        const page = cursor => remote.callTool({ name: "list", arguments: { cursor } });
        const first = await page(null);
        return page(first.next);
    }"#;
    let mut worker = Worker::start(source, Value::Null);
    for cursor in [Value::Null, json!("second")] {
        assert_eq!(
            worker.read(),
            json!({"call":"mcp.callTool","args":["remote",{"name":"list","arguments":{"cursor":cursor}}]})
        );
        worker.send(json!({"result":{"next":"second"}}));
    }
    assert_eq!(worker.finish(), json!({"result":{"next":"second"}}));
    let mut worker = Worker::start(
        "export default async function(ctx) { return ctx.store('t').get('a').catch(e => e.message); }",
        Value::Null,
    );
    assert_eq!(worker.read()["call"], "store.get");
    worker.send(json!({"error":"denied"}));
    assert_eq!(worker.finish(), json!({"result":"denied"}));
}

#[test]
fn exceptions_and_invalid_outputs_stay_private() {
    for body in [
        "throw Error('private')",
        "return Promise.reject('private')",
        "return undefined",
        "return {x:NaN}",
        "return {nested:undefined}",
        "return BigInt(1)",
        "const a = {}; a.a = a; return a",
        "return 'x'.repeat(262145)",
        "return ctx.mcp('remote').callTool({})",
        "return ctx.store('').get('id')",
        "return ctx.store('articles').listObjects('cursor')",
        "return ctx.store('articles').readObject({key:''})",
    ] {
        assert_eq!(
            invoke(body),
            json!({"error":"handler failed or exceeded limits"}),
            "{body}"
        );
    }
}

#[test]
fn isolation_no_ambient_apis_or_shared_globals() {
    assert_eq!(
        invoke("globalThis.marker = 12; return marker"),
        json!({"result":12})
    );
    assert_eq!(
        invoke(
            "return [typeof marker, typeof process, typeof require, typeof fetch, typeof console, typeof setTimeout, typeof WebAssembly, typeof Deno, typeof Bun, typeof os, typeof std]"
        ),
        json!({"result":vec!["undefined"; 11]})
    );
    let module = "import fs from 'node:fs'; export default async function() { return fs; }";
    assert!(Worker::start(module, Value::Null).finish()["error"].is_string());
    assert!(
        invoke("return await import('https://example.invalid/remote.js')")["error"].is_string()
    );
}

#[test]
fn traps_infinite_loops_memory_growth_and_pending_promises() {
    for body in [
        "while (true) {}",
        "return new Promise(() => {})",
        "while (true) await Promise.resolve()",
        "return new Uint8Array(67108864).length",
        "function f() { return f() + 1; } return f()",
    ] {
        let start = Instant::now();
        assert!(invoke(body)["error"].is_string(), "{body}");
        assert!(start.elapsed() < Duration::from_secs(6));
    }
}

#[test]
fn excessive_calls_and_invalid_replies_abort() {
    let source =
        "export default async function(ctx) { for (;;) await ctx.store('tasks').get('id') }";
    let mut worker = Worker::start(source, Value::Null);
    for _ in 0..32 {
        assert_eq!(worker.read()["call"], "store.get");
        worker.send(json!({"result":null}));
    }
    assert!(worker.finish()["error"].is_string());
    for bad in [
        json!({"result":true,"error":"denied"}),
        json!({"result":"x".repeat(262145)}),
    ] {
        let mut worker = Worker::start(source, Value::Null);
        assert_eq!(worker.read()["call"], "store.get");
        worker.send(bad);
        assert!(worker.finish()["error"].is_string());
    }
}

#[test]
fn cancellation_and_deadline_during_broker_io() {
    let source = "export default async function(ctx) { return ctx.store('tasks').get('id'); }";
    let mut cancelled = Worker::start(source, Value::Null);
    assert_eq!(cancelled.read()["call"], "store.get");
    let mut stalled = Worker::start(source, Value::Null);
    assert_eq!(stalled.read()["call"], "store.get");
    cancelled.child.kill().unwrap();
    assert!(!cancelled.child.wait().unwrap().success());
    assert_eq!(invoke("return 7"), json!({"result":7}));
    assert_eq!(stalled.finish(), json!({"error":"deadline exceeded"}));
}
